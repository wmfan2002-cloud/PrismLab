import type { AgentInstance, ApprovalWrite, AuthorizationWrite, CatalogLaunchView, CatalogLaunchWrite, ControlWrite, CoordinatorContextView, CoordinatorPreview, CoordinatorSelection, CoordinatorWakeupMode, CoordinatorWakeupWrite, CoordinatorWrite, InstanceWrite, Message, MessageWrite, NativeConsent, NativeProfilePreview, NativeProfileSelection, NativeProfileState, PendingCoordinatorWakeup, PendingCoordinatorWakeupItem, PlanContextAction, Project, ProjectCreateResult, ProjectCreateWrite, ProjectSnapshot, RecoveryWrite, RestartRequestView, RestartWrite, RunWithdrawal, RuntimeCatalog, SessionRecoveryWrite, SideQuestionAvailability, SideQuestionExchangeView, SideQuestionWrite, WorkerCard, WriteScopeOverlapKind, WriteScopeParticipant, WriteScopeWarning } from './chat/types';
import type { ServiceSnapshot, ShutdownFinish, ShutdownRetry, ShutdownWrite } from './serviceTypes';
import type { ConfigurationExpectation, ExecutionPreview, ExecutionSnapshot, PlanCreate, PlanUpdate, PlanView, RunBudgetGrant, RunBudgetWrite, TaskCustomization, TemplateCreate, TemplateUpdate, TemplateView } from './customization/types';
import { activityDetailPath, activityPath, feedPath, feedStreamPath, type FeedSource, type FeedStreamOpen } from './chat/feed/feedApi';
import type { ActivityDetail, ActivityDetailText, FeedQuery, FeedResponse } from './chat/feed/types';
import type { MaterialCreate, MaterialPage, MaterialUpdate, MaterialView, RunMaterials, RunMaterialsQuery, TaskMaterials, TaskMaterialsWrite } from './materials/types';
import type { ConversationSummary, ConversationTeamPreferencesView, NativeRuntimeLogin, ModelChoice, ResolvedConversationRef, ScratchProjectResult, Team, TeamEnabledState } from './chat/types';
import type { TeamOverview } from './conversations/types';
import type { PublishedMaterial } from './materials/types';
import type { AuthorizationRevokeWrite, DispatchResourceWrite, DispatchRule, DispatchRulePreview, DispatchRuleWrite, DispatchSelection, ExecutionPolicyState, ExecutionPolicyWrite, GovernedAuthorization, GovernedDispatchWrite, ResourceDeliveryState, ResourceRoutingMode, ResourceSelectionMethod, ResourceUsageStatus, RoutedResourceStatus, RunReason, RunResourceRoutingView, RunResourceUsageView, RunRoutedResourceView, RunSideEffectCheck, SideEffectCheckWrite, TaskExecutionPolicy, WorkerResourceSummary } from './execution/types';
import type { RunToolEvidence } from './execution/toolEvidenceTypes';
import type { SessionStartupFailure } from './execution/startupFailure';
import type { BuiltinCatalog, McpCheck, LocalResourceImport, LocalResourceInventory, LocalResourcePreview, OnDemandResource, ResourceDelete, ResourceReceipt, ResourceRouting, ResourceView, ResourceWrite } from './resources/types';
import type { MaterialEvidenceRef, PdfExcerpt, PdfExcerptRequest, TextExcerpt, TextExcerptRequest } from './evidence/types';
import type { DraftReceipt, DraftSnapshot, DraftWrite } from './drafts/types';
import type { GitCommitRequest, GitCommitResponse, GitPushRequest, GitPushResponse, GitStageRequest, GitStageResponse, OpenEditorResult, WorkspaceFileSearch, WorkspaceFileSnapshot } from './files/types';
import type { ProjectSearchResult } from './search/types';
import type { RegisteredTaskChanges } from './changes/types';
import type { NativeLoginTerminalPreview, NativeLoginTerminalReceipt, NativeLoginTerminalScope, StorageLocations, StorageOpenResult, StorageOpenWrite, TeamPreferences } from './settings/types';
import type { ProjectRelocationPreview, ProjectRelocationState, ProjectRelocationView, ProjectRelocationWrite } from './projects/types';
import type { FrozenRunUsagePrice, UsagePricingView, UsagePricingWrite } from './pricing/types';
import type { ProcessResourceView } from './processes/types';
import { ResourceApi } from './resources/resourceApi';
import type { NativeBackgroundView } from './processes/backgroundTypes';
import type { NativeQuotaView } from './processes/quotaTypes';
import { ProjectKnowledgeApi } from './materials/ProjectKnowledgeApi';
import { ExperimentLedgerApi } from './materials/ExperimentLedgerApi';
import { IndependentReviewApi } from './reviews/IndependentReviewApi';
import { MaterialCommentsApi } from './materials/MaterialCommentsApi';
import { LocalBackupApi } from './settings/localBackupApi';
import type { DiagramReadResult, DiagramSummary, DiagramSyncClient, DiagramWriteResult } from './diagrams/types';
import type { GitStatusSnapshot } from './shell/statusBarContext';
import { getRuntimeConnection, resolveApiUrl, setRuntimeConnection } from './runtimeConnection';

export type {
  CoordinatorContextView,
  CoordinatorWakeupMode,
  CoordinatorWakeupWrite,
  PendingCoordinatorWakeup,
  PendingCoordinatorWakeupItem,
  GitCommitRequest,
  GitCommitResponse,
  GitPushRequest,
  GitPushResponse,
  GitStageRequest,
  GitStageResponse,
  PlanContextAction,
  ResourceRoutingMode,
  ResourceSelectionMethod,
  ResourceDeliveryState,
  RoutedResourceStatus,
  ResourceUsageStatus,
  RunRoutedResourceView,
  RunResourceUsageView,
  RunResourceRoutingView,
  SideQuestionAvailability,
  SideQuestionExchangeView,
  SideQuestionWrite,
  WorkerResourceSummary,
  WriteScopeOverlapKind,
  WriteScopeParticipant,
  WriteScopeWarning,
};

export interface LibraryMetadata {
  task_types: string[];
  triggers: string[];
  deliverables: string[];
  exclusions: string[];
  dependencies: string[];
  automatic: boolean;
  method_group?: string;
  language?: 'zh' | 'en';
  data_flow?: string;
  requires?: string;
}

export type DomainApprovalPolicy = 'ask' | 'allow_in_scope';
export type GranularApprovalDomains = {
  sandbox: DomainApprovalPolicy;
  rules: DomainApprovalPolicy;
  skill: DomainApprovalPolicy;
  request_permissions: DomainApprovalPolicy;
  mcp_elicitations: DomainApprovalPolicy;
};
export type FineToolRules = { mode: 'all_ask' } | { mode: 'task_approved'; edit_roots: string[]; test_commands: { directory: string; command: string }[] };
export type FineRuleGrant = { authorization_id: string; revision: number; instance_id: string; workspace: string; rules: FineToolRules; domains?: GranularApprovalDomains | null };
export type Requirements = {
  goal: string;
  work_scope: string;
  deliverables: string[];
  acceptance_criteria: string[];
  fine_rules?: FineToolRules | null;
};
export type Revision = { number: number; requirements: Requirements; reason: string | null };
export type TaskStatus = 'awaiting_authorization' | 'pending_execution' | 'running' | 'awaiting_review' | 'completed' | 'needs_attention' | 'paused' | 'cancelled';
export type Action = 'revise' | 'pause' | 'resume' | 'cancel' | 'reopen';
export type TaskSummary = {
  id: string; project_id: string; coordinator_id: string | null; version: string;
  status: TaskStatus; control: 'active' | 'paused' | 'cancelled'; current_revision: Revision;
  run_count: number; submission_count: number; available_actions: Action[];
};
export type Run = {
  fine_rule_grants?: FineRuleGrant[];
  id: string; instance_id: string; dispatched_revision: number; adopted_revisions: number[];
  authorized_revisions?: number[]; delivered_revisions?: number[]; pending_revision_authorizations?: number[];
  delivered: boolean; started: boolean; exit: 'succeeded' | 'failed' | 'interrupted' | null; review_closed: boolean;
  execution_snapshot?: ExecutionSnapshot | null; dependency_premise_changed?: boolean; admitted_turns?: number; turn_budget_exhausted?: boolean;
  authorized_turn_limit?: number | null; budget_grants?: RunBudgetGrant[];
  coordinator_id?: string | null; withdrawal?: RunWithdrawal | null;
  reason?: RunReason; dispatch_selection?: DispatchSelection | null; side_effect_checks?: RunSideEffectCheck[];
  tool_evidence?: RunToolEvidence | null;
  resource_routing?: RunResourceRoutingView | null;
  startup_failure?: SessionStartupFailure | null;
  /** Saved with this Run's first admitted turn; old Runs have no price snapshot. */
  usage_price?: FrozenRunUsagePrice | null;
};
export type Submission = {
  id: string; run_id: string; revision: number; summary: string;
  artifacts: string[]; checks: string[]; remaining_work: string[]; outcome?: 'completed' | 'blocked' | 'no_change';
};
export type ReviewOutcome = 'accepted' | 'needs_evidence' | 'rework';
export type CriterionAssessment = { criterion_index: number; verdict: 'satisfied' | 'not_satisfied' | 'uncertain'; evidence: { source: 'executor_report' | 'lab_observation' | 'user_confirmation'; detail: string }[] };
export type TaskReview = { id: string; submission_id: string; revision: number; actor: { kind: 'user' | 'coordinator'; instance_id: string | null }; outcome: ReviewOutcome; rationale: string; assessments: CriterionAssessment[] };
export type ExecutionAction = 'dispatch' | 'review' | 'deliver_revision';
export type TaskDetail = TaskSummary & { revisions: Revision[]; runs: Run[]; submissions: Submission[]; execution_actions?: ExecutionAction[]; current_review_candidate_id?: string | null; current_acceptance_id?: string | null; reviews?: TaskReview[]; customization?: TaskCustomization | null; coordinator_history?: { command_id: string; from_instance_id: string | null; to_instance_id: string | null; reason: string }[]; execution_policy?: ExecutionPolicyState | null; governed_authorizations?: GovernedAuthorization[] };
export type DispatchWrite = DispatchResourceWrite & { command_id: string; expected_version: string; revision: number; instance_id: string; reason: string; expected_configuration?: ConfigurationExpectation };
export type RevisionDeliveryWrite = { command_id: string; expected_version: string; revision: number; run_id: string; reason: string };
export type ReviewWrite = { command_id: string; expected_version: string; revision: number; submission_id: string; outcome: ReviewOutcome; rationale: string; assessments: CriterionAssessment[] };
export type DispatchResponse = CommandResponse & { run_id: string };
export type Audit = { sequence: string; command_id: string; operation: string; version: string };
export type Workspace = {
  project_id: string; workspace: string; conversation_id?: string; conversation_name?: string;
  capabilities: { task_editing: boolean; agent_execution: boolean; coordinator_chat: boolean };
};
export type SessionSummary = {
  session_id: string; version: string; instance_id: string; runtime: string; runtime_version: string;
  native_confirmed: boolean; attempt_count: number;
  current_attempt: {
    id: string; kind: 'creation' | 'resume'; state: 'planned' | 'starting' | 'active' | 'reconcile' | 'closed';
    run_binding: { task: string; run: string; revision: number } | null;
    /** Launch observation of this attempt; null for attempts launched before observations. */
    observation?: AttemptObservation | null;
    startup_failure?: SessionStartupFailure | null;
  };
};
/** CONFIG DESIGN §6.2: identifiers, labels and the endpoint host only — never a URL or key. */
export type AttemptObservation = {
  source_kind: string;
  attribution: 'lab_channel' | 'no_lab_channel' | 'drifted' | 'channel_changed' | 'private_profile' | 'unavailable' | 'unknown';
  runtime_version: string; resumed: boolean;
  channel_id: string | null; channel_version: string | null; channel_label: string | null;
  provider_label: string | null; protocol: string | null; base_host: string | null;
  channel_model: string | null; requested_model: string | null; requested_provider: string | null;
  confirmed: boolean; observed_model: string | null; observed_provider: string | null;
  requested_effort?: string | null; observed_effort?: string | null;
  observed_at_ms: number | null; confirmed_at_ms: number | null;
  header_capture?: NativeHeaderObservation | null;
};
export type NativeHeaderGap = 'unread' | 'unsupported_format' | 'selection_unknown' | 'dynamic_value' | 'invalid_header_value' | 'limit_exceeded' | 'project_layer_unconfirmed';
export type NativeHeaderObservation = { initial_gaps: NativeHeaderGap[]; gaps: NativeHeaderGap[]; project_layers?: { distance_from_cwd: number; read: 'absent' | 'read' | 'unread' | 'not_observed'; gaps: NativeHeaderGap[] }[] };
export type Page<T> = { items: T[]; next_after: string | null };
export type CreateTask = { command_id: string; task_id: string; requirements: Requirements; rule_ref?: { rule_id: string; version: string }; rule_exception?: boolean };
export type TaskCommand = {
  command_id: string; expected_version: string;
  action:
    | { type: 'revise'; expected_revision: number; reason: string; requirements: Requirements }
    | { type: 'pause' | 'cancel'; reason: string }
    | { type: 'resume' }
    | { type: 'reopen'; destination: 'review' | 'rework'; reason: string };
};
export type CommandResponse = { command_id: string; committed_version: string; task: TaskDetail };

export class ApiError extends Error {
  constructor(public readonly code: string, message: string, public readonly status = 0) {
    super(message); this.name = 'ApiError';
  }
  get uncertain() { return this.status === 0 || this.status >= 500; }
}

export function asApiError(error: unknown): ApiError {
  return error instanceof ApiError ? error : new ApiError('network_error', '无法连接本地服务。请检查启动终端是否仍在运行。');
}

const TOKEN_KEY = 'prismlab.connection-token';
function isDesktopRuntime(): boolean {
  if (getRuntimeConnection().mode === 'desktop') return true;
  if (typeof window === 'undefined') return false;
  const candidate = (window as unknown as { __TAURI_INTERNALS__?: { invoke?: unknown } }).__TAURI_INTERNALS__;
  return typeof candidate?.invoke === 'function';
}
/** Consumes only a new launch link; an unrelated fragment must not reload the saved key. */
export function readLaunchToken(): string | null {
  if (isDesktopRuntime()) return null;
  const params = new URLSearchParams(window.location.hash.slice(1));
  const token = params.get('token');
  if (token !== null) {
    window.history.replaceState(null, '', window.location.pathname + window.location.search);
  }
  return token;
}
export function readToken(): string {
  if (isDesktopRuntime()) {
    return getRuntimeConnection().token;
  }
  const token = readLaunchToken();
  if (token !== null) {
    saveToken(token);
    return token;
  }
  try { return window.sessionStorage.getItem(TOKEN_KEY) ?? ''; } catch { return ''; }
}
export function saveToken(token: string) {
  if (isDesktopRuntime()) {
    setRuntimeConnection({ mode: 'desktop', token });
    return;
  }
  try {
    if (token) window.sessionStorage.setItem(TOKEN_KEY, token);
    else window.sessionStorage.removeItem(TOKEN_KEY);
  } catch { /* A tab with storage disabled can still use its in-memory connection. */ }
  setRuntimeConnection({ token });
}
export function newId(prefix: string) { return `${prefix}-${crypto.randomUUID()}`; }

export type DirectoryPickerState = 'pending' | 'selected' | 'cancelled' | 'failed';
export type DirectoryPickerResult = {
  request_id: string;
  state: DirectoryPickerState;
  directory: string | null;
  message: string | null;
};
export type DiagramPageSummaryDto = {
  id: string;
  name: string;
  node_count: number;
  edge_count: number;
};
export type DiagramListItem = {
  path: string;
  byte_length: number;
  modified_ms: number;
  etag: string;
  page_count: number;
  pages: DiagramPageSummaryDto[];
};
export type DiagramListResponse = {
  items: DiagramListItem[];
  total: number;
  truncated: boolean;
};
export type DiagramContentResponse = {
  path: string;
  etag: string;
  modified_ms: number;
  byte_length: number;
  xml: string;
  model: unknown;
};
export type DiagramWriteResponse = {
  path: string;
  etag: string;
  modified_ms: number;
  byte_length: number;
  created: boolean;
  model: unknown;
};
export type DiagramOpsResponse = DiagramWriteResponse & {
  xml: string;
};
export type DiagramDeleteResponse = {
  deleted: boolean;
  path: string;
};
export type DiagramRenameResponse = {
  old_path: string;
  path: string;
  new_path: string;
  etag: string;
  modified_ms: number;
  byte_length: number;
};
export type RevealWorkspacePathResult = {
  opened: boolean;
  path: string;
};
export type OpenTerminalResult = {
  opened: boolean;
  directory: string;
  terminal: string;
};
export type WorkspaceGrepLineMatch = {
  line: number;
  column: number;
  text: string;
  match_start: number;
  match_end: number;
};
export type WorkspaceGrepFileMatches = {
  path: string;
  matches: WorkspaceGrepLineMatch[];
};
export type WorkspaceGrepResponse = {
  query: string;
  case_sensitive: boolean;
  truncated: boolean;
  total_matches: number;
  files: WorkspaceGrepFileMatches[];
};
export type WorkspaceDirEntry = {
  name: string;
  path: string;
  kind: 'dir' | 'file';
  size?: number;
};
export type WorkspaceDirEntriesResponse = {
  dir: string;
  items: WorkspaceDirEntry[];
  truncated: boolean;
};
export type GitDiffScope = 'working' | 'staged' | 'commit';
export type GitDiffResponse = {
  is_git_repo: boolean;
  scope: string;
  path?: string | null;
  oid?: string | null;
  diff: string;
  truncated: boolean;
};
export type GitLogFileEntry = {
  status: string;
  path: string;
};
export type GitLogCommitEntry = {
  oid: string;
  short_oid: string;
  subject: string;
  author: string;
  date: string;
  refs: string[];
  files: GitLogFileEntry[];
};
export type GitLogResponse = {
  is_git_repo: boolean;
  commits: GitLogCommitEntry[];
};
export type AppUpdateStatus =
  | 'idle'
  | 'checking'
  | 'up_to_date'
  | 'available'
  | 'unconfigured'
  | 'error';
export type AppUpdateDownloadPhase =
  | 'idle'
  | 'downloading'
  | 'verifying'
  | 'ready'
  | 'installing'
  | 'error';
export type AppUpdateDownloadState = {
  phase: AppUpdateDownloadPhase;
  version?: string | null;
  downloaded_bytes: number;
  total_bytes?: number | null;
  progress_percent?: number | null;
  verified_sha256?: string | null;
  file_name?: string | null;
  error?: string | null;
};
export type AppUpdateInstallAction = 'run_installer' | 'open_dmg';
export type AppUpdateChangelogEntry = {
  version: string;
  date?: string | null;
  title?: string | null;
  notes: string;
  release_page_url?: string | null;
};
export type AppUpdateView = {
  current_version: string;
  status: AppUpdateStatus;
  latest_version?: string | null;
  release_notes?: string | null;
  release_date?: string | null;
  download_url?: string | null;
  download_sha256?: string | null;
  can_in_app_install?: boolean;
  install_action?: AppUpdateInstallAction | null;
  release_page_url?: string | null;
  changelog_url?: string | null;
  changelog?: AppUpdateChangelogEntry[];
  download?: AppUpdateDownloadState;
  manifest_url: string;
  configured: boolean;
  checked_at_ms?: number | null;
  error?: string | null;
};
export type AppUpdateOpenDownloadResult = {
  opened: boolean;
  url?: string | null;
  message?: string | null;
};
export type AppUpdateInstallResult = {
  launched: boolean;
  version?: string | null;
  file_name?: string | null;
};
export type HtmlSandboxPublishResponse = {
  render_id: string;
  url: string;
  bytes: number;
};

// Wave 2 — C5-2 Curated Skills & ContextManifest DTOs
export type CuratedSkillStatus =
  | { status: 'active' }
  | { status: 'archived'; archived_at_ms: number; reason: string; archived_by: string };
export type SkillRevisionRecord = {
  revision: number;
  sha256: string;
  created_at_ms: number;
  actor: string;
  summary: string;
  content_bytes: number;
  spdx_license: string | null;
  origin_run_id: string | null;
};
export type SkillStatusEvent =
  | { event: 'registered'; at_ms: number; actor: string }
  | { event: 'revised'; at_ms: number; actor: string; revision: number }
  | { event: 'archived'; archived_at_ms: number; reason: string; archived_by: string }
  | { event: 'restored'; restored_at_ms: number; restored_by: string };
export type CuratedSkillRecord = {
  format_version: number;
  generation: number;
  skill_id: string;
  current_revision: number;
  status: CuratedSkillStatus;
  revisions: SkillRevisionRecord[];
  status_history: SkillStatusEvent[];
};
export type CuratedSkillWriteRequest = {
  skill_id: string;
  content: string;
  expected_revision?: number | null;
  actor: string;
  summary: string;
  spdx_license?: string | null;
  origin_run_id?: string | null;
};
export type CuratedSkillArchiveRequest = {
  actor: string;
  reason: string;
};
export type CuratedSkillRestoreRequest = {
  actor: string;
};
export type CuratedSkillRevisionContent = {
  skill_id: string;
  revision: number;
  sha256: string;
  content: string;
};

export type SkillDeliveryMode = 'full_injected' | 'on_demand_reference';
export type ManifestMember = {
  instance_id: string;
  role: string;
  display_name?: string | null;
  model?: string | null;
  thinking?: string | null;
};
export type ManifestMaterial = {
  material_id: string;
  version: number;
  display_name: string;
  content_sha256: string;
  injected_bytes: number;
};
export type ManifestSkill = {
  skill_id: string;
  version?: string | null;
  delivery_mode: SkillDeliveryMode;
  reference_path: string;
  core_sha256?: string | null;
  injected_bytes: number;
};
export type ManifestMcpServer = {
  server_id: string;
  display_name: string;
  tools: string[];
  injected_bytes: number;
};
export type ContextManifest = {
  manifest_version: number;
  run_id: string;
  task_id: string;
  revision: number;
  captured_at_ms: number;
  coordinator_instance: string | null;
  executor_instance: string;
  team_members: ManifestMember[];
  materials: ManifestMaterial[];
  skills: ManifestSkill[];
  mcp_servers: ManifestMcpServer[];
  total_injected_bytes: number;
  truncated: boolean;
};
export type ContextManifestValidateRequest = {
  manifest_version?: number;
  run_id: string;
  task_id: string;
  revision: number;
  captured_at_ms: number;
  coordinator_instance?: string | null;
  executor_instance: string;
  team_members?: ManifestMember[];
  materials?: ManifestMaterial[];
  skills?: ManifestSkill[];
  mcp_servers?: ManifestMcpServer[];
  total_injected_bytes: number;
  truncated?: boolean;
};
export type SkillDeliveryBytes = {
  skill_id: string;
  delivery_mode: SkillDeliveryMode;
  injected_bytes: number;
};
export type ManifestComponentBytes = {
  materials_injected_bytes: number;
  skills_injected_bytes: number;
  mcp_injected_bytes: number;
  total_injected_bytes: number;
};
export type ContextManifestValidationResponse = {
  manifest: ContextManifest;
  digest_sha256: string;
  component_bytes: ManifestComponentBytes;
  skill_deliveries: SkillDeliveryBytes[];
};

// Wave 2 — C5-3 Research Curated Skills & ORX Parse DTOs
export type ResearchSkillCategory =
  | 'literature'
  | 'experiment_design'
  | 'data_and_figures'
  | 'paper_writing'
  | 'peer_review'
  | 'reproducibility';
export type ResearchCuratedSkillItem = {
  id: string;
  name: string;
  category: ResearchSkillCategory;
  spdx_license: string;
  source_repo: string;
  source_path: string;
  summary: string;
  tags: string[];
  excluded_subpaths: string[];
  verified_audit_date: string;
};
export type ResearchCuratedSkillsResponse = {
  audit_policy: string;
  count: number;
  items: ResearchCuratedSkillItem[];
};
export type OrxParseRequest = {
  lines: string[];
  observed_at_ms?: number;
};
export type OrxMetricPoint = {
  step: number | null;
  value: number;
  observed_at_ms: number;
};
export type OrxMetricSeries = {
  name: string;
  points: OrxMetricPoint[];
  min: number;
  max: number;
  latest: number;
  dropped_points: number;
};
export type OrxExperimentProgress = {
  done: number;
  total: number;
  unit: string | null;
  reported_eta_sec: number | null;
  estimated_eta_sec: number | null;
  observed_at_ms: number;
};
export type OrxExperimentArtifact = {
  path: string;
  kind: string | null;
  label: string | null;
  observed_at_ms: number;
};
export type OrxExperimentStatus = {
  phase: string;
  note: string | null;
  observed_at_ms: number;
};
export type OrxParseResponse = {
  events_parsed: number;
  series: Record<string, OrxMetricSeries>;
  progress: OrxExperimentProgress | null;
  artifacts: OrxExperimentArtifact[];
  latest_status: OrxExperimentStatus | null;
};

/** `POST`/`DELETE /agent-runtimes/{runtime}/executable-path`: the path the service verified and saved, or the cleared state. */
export type RuntimeExecutablePathReceipt = { runtime: string; path: string | null; method?: 'manual'; status: 'saved' | 'cleared' | 'unchanged' };
/** `POST /agent-runtimes/{runtime}/version`: one `--version` run the user asked for; `version` is the program's own output. */
export type RuntimeVersionCheck = {
  runtime: string; status: 'verified' | 'unverified' | 'unavailable';
  path?: string | null; version?: string | null; version_source?: string | null;
  code?: string | null; reason?: string | null; repair_suggestion?: string | null;
};

const runtimeCatalogInvalidationListeners = new Set<() => void>();
export function subscribeRuntimeCatalogInvalidation(listener: () => void): () => void {
  runtimeCatalogInvalidationListeners.add(listener);
  return () => {
    runtimeCatalogInvalidationListeners.delete(listener);
  };
}
function notifyRuntimeCatalogInvalidated(): void {
  for (const listener of runtimeCatalogInvalidationListeners) listener();
}
/** Agent detection on a cold cache can take several seconds per scan; see `ApiClient.agentRuntimes`. */
const RUNTIME_CATALOG_TIMEOUT_MS = 45000;
const runtimeCatalogRequests = new Map<string, Promise<RuntimeCatalog>>();

export class ApiClient implements FeedSource {
  get baseUrl(): string { return resolveApiUrl('/api/v1', this.apiOrigin); }
  constructor(
    public readonly token: string,
    public readonly transport: typeof fetch = (input, init) => globalThis.fetch(input, init),
    private readonly projectId?: string,
    public readonly conversationId?: string,
    public readonly apiOrigin?: string,
  ) {}
  /** The client carries an immutable team scope; changing the selected browser tab never changes a pending request. */
  private scopedPath(path: string): string {
    if (!this.conversationId || !path.startsWith('/projects/')) return path;
    if (!this.projectId) throw new ApiError('conversation_scope_missing', '对话缺少所属项目。', 400);
    const root = projectPath(this.projectId);
    if (path !== root && !path.startsWith(`${root}/`) && !path.startsWith(`${root}?`)) throw new ApiError('conversation_scope_mismatch', '此操作不属于当前对话的项目。', 400);
    const suffix = path.slice(root.length);
    // The conversation registry and explicitly published versions are Project-level, never a team's private records.
    if (/^\/(conversations|published-materials|team-overview|attachments|files|diagrams|git-status|git-diff|git-log|git|time-travel|search|diagnostics|relocation|skills|context-manifest)(?:[/?]|$)/.test(suffix)) return path;
    return `${root}/conversations/${encodeURIComponent(this.conversationId)}${suffix}`;
  }
  private nativeLoginScope(scope: NativeLoginTerminalScope): NativeLoginTerminalScope {
    if (!this.conversationId) return scope;
    if (!this.projectId) throw new ApiError('conversation_scope_missing', '对话缺少所属项目。', 400);
    if ((scope.project_id && scope.project_id !== this.projectId) || (scope.conversation_id && scope.conversation_id !== this.conversationId)) throw new ApiError('conversation_scope_mismatch', '此操作不属于当前对话。', 400);
    return { ...scope, project_id: this.projectId, conversation_id: this.conversationId };
  }
  /**
   * Saves one file the user attached in the Project's workspace (`attachments/<date>/`) and returns its path there.
   * The file goes as the raw request body; nothing about it is sent anywhere else.
   */
  async uploadAttachment(projectId: string, file: Blob, name: string): Promise<{ path: string; bytes: number }> {
    const controller = new AbortController(); const timeout = window.setTimeout(() => controller.abort(), 120000);
    let response: Response;
    try {
      response = await this.transport(`${this.baseUrl}${projectPath(projectId)}/attachments?name=${encodeURIComponent(name)}`, {
        method: 'POST', headers: { Authorization: `Bearer ${this.token}`, 'Content-Type': 'application/octet-stream' },
        cache: 'no-store', credentials: 'omit', signal: controller.signal, body: file,
      });
    } catch { window.clearTimeout(timeout); throw asApiError(null); }
    let payload: unknown;
    try { payload = await response.json(); }
    catch { throw new ApiError('invalid_response', '本地服务返回了无法读取的响应，请重新连接后核对。', response.ok ? 0 : response.status); }
    finally { window.clearTimeout(timeout); }
    if (!response.ok) {
      const error = (payload as { error?: { code?: string; message?: string } })?.error;
      throw new ApiError(error?.code ?? 'request_failed', error?.message ?? '附件没有保存成功。', response.status);
    }
    return payload as { path: string; bytes: number };
  }

  private async request<T>(path: string, body?: unknown, method?: string, options?: { signal?: AbortSignal; timeoutMs?: number }): Promise<T> {
    let response: Response;
    const url = `${this.baseUrl}${this.scopedPath(path)}`;
    const controller = new AbortController();
    let timedOut = false;
    const abort = () => controller.abort();
    const timeout = window.setTimeout(() => {
      timedOut = true;
      controller.abort();
    }, options?.timeoutMs ?? 12000);
    options?.signal?.addEventListener('abort', abort, { once: true });
    if (options?.signal?.aborted) controller.abort();
    const cleanup = () => { window.clearTimeout(timeout); options?.signal?.removeEventListener('abort', abort); };
    const requestMethod = method ?? (body === undefined ? 'GET' : 'POST');
    try {
      response = await this.transport(url, {
        method: requestMethod,
        headers: { Authorization: `Bearer ${this.token}`, ...(body === undefined ? {} : { 'Content-Type': 'application/json' }) },
        cache: 'no-store', credentials: 'omit', signal: controller.signal,
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      });
    } catch {
      cleanup();
      if (options?.signal?.aborted) throw new ApiError('aborted', '请求已取消。', 0);
      if (timedOut) throw new ApiError('request_timeout', '本地服务响应超时，请稍后重试。', 0);
      throw asApiError(null);
    }
    let payload: unknown;
    try { payload = await response.json(); }
    catch { throw new ApiError('invalid_response', '本地服务返回了无法读取的响应，请重新连接后核对。', response.ok ? 0 : response.status); }
    finally { cleanup(); }
    if (!response.ok) {
      const error = (payload as { error?: { code?: string; message?: string } })?.error;
      throw new ApiError(error?.code ?? 'request_failed', error?.message ?? '请求未成功，请刷新状态后重试。', response.status);
    }
    return payload as T;
  }
  forProject(id: string) {
    if (this.conversationId && id !== this.projectId) throw new ApiError('conversation_scope_mismatch', '此操作不属于当前对话的项目。', 400);
    return new ApiClient(this.token, this.transport, id, this.conversationId, this.apiOrigin);
  }
  forConversation(projectId: string, conversationId: string) { return new ApiClient(this.token, this.transport, projectId, conversationId, this.apiOrigin); }
  conversations(projectId: string) { return this.request<{ items: ConversationSummary[] }>(`${projectPath(projectId)}/conversations`); }
  resolveConversation(conversationId: string, options?: { includeExcerpt?: boolean; signal?: AbortSignal }) {
    const query = options?.includeExcerpt ? '?include_excerpt=true' : '';
    return this.request<ResolvedConversationRef>(
      `/conversations/resolve/${encodeURIComponent(conversationId)}${query}`,
      undefined,
      'GET',
      { signal: options?.signal },
    );
  }
  listWorkspaceEntries(projectId: string, dir = '', signal?: AbortSignal) {
    const suffix = dir ? `?${new URLSearchParams({ dir })}` : '';
    return this.request<WorkspaceDirEntriesResponse>(`${projectPath(projectId)}/files/entries${suffix}`, undefined, 'GET', { signal });
  }
  workspaceFileSearch(projectId: string, query: string, signal?: AbortSignal) { return this.request<WorkspaceFileSearch>(`${projectPath(projectId)}/files/search?${new URLSearchParams({ query })}`, undefined, 'GET', { signal }); }
  grepWorkspaceFiles(
    projectId: string,
    options: { q: string; caseSensitive?: boolean; pathGlob?: string; limit?: number; signal?: AbortSignal },
    signal?: AbortSignal,
  ) {
    const params = new URLSearchParams({ q: options.q });
    if (options.caseSensitive) params.set('case_sensitive', '1');
    if (options.pathGlob) params.set('path_glob', options.pathGlob);
    if (options.limit !== undefined) params.set('limit', String(options.limit));
    return this.request<WorkspaceGrepResponse>(
      `${projectPath(projectId)}/files/grep?${params}`,
      undefined,
      'GET',
      { signal: signal ?? options.signal },
    );
  }
  projectSearch(projectId: string, query: string, signal?: AbortSignal) { return this.request<ProjectSearchResult>(`${projectPath(projectId)}/search?${new URLSearchParams({ query })}`, undefined, 'GET', { signal }); }
  openWorkspaceFileEditor(projectId: string, body: { path: string; line?: number }) { return this.request<OpenEditorResult>(`${projectPath(projectId)}/files/open-editor`, body); }
  revealWorkspacePath(projectId: string, path?: string) {
    return this.request<RevealWorkspacePathResult>(
      `${projectPath(projectId)}/files/reveal`,
      path !== undefined ? { path } : {},
    );
  }
  openWorkspaceTerminal(projectId: string, path?: string) {
    return this.request<OpenTerminalResult>(
      `${projectPath(projectId)}/files/open-terminal`,
      path !== undefined ? { path } : {},
      'POST',
      { timeoutMs: 20000 },
    );
  }
  gitStatus(projectId: string, signal?: AbortSignal) {
    return this.request<GitStatusSnapshot>(`${projectPath(projectId)}/git-status`, undefined, 'GET', { signal });
  }
  gitDiff(
    projectId: string,
    options?: {
      scope?: GitDiffScope;
      path?: string;
      oid?: string;
      staged?: boolean;
      commit?: string;
      signal?: AbortSignal;
    },
    signal?: AbortSignal,
  ) {
    const params = new URLSearchParams();
    const oid = options?.oid ?? options?.commit;
    const scope = options?.scope ?? (oid ? 'commit' : options?.staged ? 'staged' : undefined);
    if (scope) params.set('scope', scope);
    if (options?.path) params.set('path', options.path);
    if (oid) params.set('oid', oid);
    const suffix = params.size ? `?${params}` : '';
    return this.request<GitDiffResponse>(
      `${projectPath(projectId)}/git-diff${suffix}`,
      undefined,
      'GET',
      { signal: signal ?? options?.signal },
    );
  }
  gitLog(
    projectId: string,
    options?: { limit?: number; signal?: AbortSignal },
    signal?: AbortSignal,
  ) {
    const params = new URLSearchParams();
    if (options?.limit !== undefined) params.set('limit', String(options.limit));
    const suffix = params.size ? `?${params}` : '';
    return this.request<GitLogResponse>(
      `${projectPath(projectId)}/git-log${suffix}`,
      undefined,
      'GET',
      { signal: signal ?? options?.signal },
    );
  }
  projectGitStage(projectId: string, body: GitStageRequest) {
    return this.request<GitStageResponse>(`${projectPath(projectId)}/git/stage`, body);
  }
  projectGitCommit(projectId: string, body: GitCommitRequest) {
    return this.request<GitCommitResponse>(`${projectPath(projectId)}/git/commit`, body, 'POST', { timeoutMs: 35000 });
  }
  projectGitPush(projectId: string, body: GitPushRequest) {
    return this.request<GitPushResponse>(`${projectPath(projectId)}/git/push`, body, 'POST', { timeoutMs: 125000 });
  }
  diagrams(projectId: string, options?: { prefix?: string; limit?: number; signal?: AbortSignal }) {
    const params = new URLSearchParams();
    if (options?.prefix) params.set('prefix', options.prefix);
    if (options?.limit !== undefined) params.set('limit', String(options.limit));
    const suffix = params.size ? `?${params}` : '';
    return this.request<DiagramListResponse>(`${projectPath(projectId)}/diagrams${suffix}`, undefined, 'GET', { signal: options?.signal, timeoutMs: 20000 });
  }
  diagramRead(projectId: string, path: string, options?: { page?: string; ifNoneMatch?: undefined; signal?: AbortSignal }): Promise<DiagramContentResponse>;
  diagramRead(projectId: string, path: string, options: { page?: string; ifNoneMatch: string; signal?: AbortSignal }): Promise<DiagramContentResponse | null>;
  diagramRead(projectId: string, path: string, options?: { page?: string; ifNoneMatch?: string; signal?: AbortSignal }): Promise<DiagramContentResponse | null>;
  async diagramRead(projectId: string, path: string, options?: { page?: string; ifNoneMatch?: string; signal?: AbortSignal }): Promise<DiagramContentResponse | null> {
    const params = new URLSearchParams({ path });
    if (options?.page) params.set('page', options.page);
    const url = `${this.baseUrl}${this.scopedPath(`${projectPath(projectId)}/diagrams/content?${params}`)}`;
    const controller = new AbortController();
    let timedOut = false;
    const abort = () => controller.abort();
    const timeout = window.setTimeout(() => {
      timedOut = true;
      controller.abort();
    }, 20000);
    options?.signal?.addEventListener('abort', abort, { once: true });
    if (options?.signal?.aborted) controller.abort();
    const cleanup = () => { window.clearTimeout(timeout); options?.signal?.removeEventListener('abort', abort); };
    let response: Response;
    try {
      response = await this.transport(url, {
        method: 'GET',
        headers: {
          Authorization: `Bearer ${this.token}`,
          ...(options?.ifNoneMatch ? { 'If-None-Match': options.ifNoneMatch } : {}),
        },
        cache: 'no-store',
        credentials: 'omit',
        signal: controller.signal,
      });
    } catch {
      cleanup();
      if (options?.signal?.aborted) throw new ApiError('aborted', '请求已取消。', 0);
      if (timedOut) throw new ApiError('request_timeout', '本地服务响应超时，请稍后重试。', 0);
      throw asApiError(null);
    }
    if (response.status === 304) {
      cleanup();
      return null;
    }
    let payload: unknown;
    try { payload = await response.json(); }
    catch { throw new ApiError('invalid_response', '本地服务返回了无法读取的图表响应，请重试。', response.ok ? 0 : response.status); }
    finally { cleanup(); }
    if (!response.ok) {
      const error = (payload as { error?: { code?: string; message?: string } })?.error;
      throw new ApiError(error?.code ?? 'diagram_read_failed', error?.message ?? '未能读取工作区图表，请重试。', response.status);
    }
    return payload as DiagramContentResponse;
  }
  diagramWrite(projectId: string, body: { path: string; xml: string; page?: string; expected_etag?: string | null; create_if_missing?: boolean; must_not_exist?: boolean }, signal?: AbortSignal) {
    return this.request<DiagramWriteResponse>(`${projectPath(projectId)}/diagrams/content`, body, 'PUT', { signal, timeoutMs: 30000 });
  }
  diagramOps(projectId: string, body: Record<string, unknown>, signal?: AbortSignal) {
    return this.request<DiagramOpsResponse>(`${projectPath(projectId)}/diagrams/ops`, body, 'POST', { signal, timeoutMs: 30000 });
  }
  async diagramDelete(
    projectId: string,
    path: string,
    expectedEtag?: string | null,
    signal?: AbortSignal,
  ): Promise<DiagramDeleteResponse> {
    const params = new URLSearchParams({ path });
    const url = `${this.baseUrl}${this.scopedPath(`${projectPath(projectId)}/diagrams/content?${params}`)}`;
    const controller = new AbortController();
    let timedOut = false;
    const abort = () => controller.abort();
    const timeout = window.setTimeout(() => {
      timedOut = true;
      controller.abort();
    }, 20000);
    signal?.addEventListener('abort', abort, { once: true });
    if (signal?.aborted) controller.abort();
    const cleanup = () => { window.clearTimeout(timeout); signal?.removeEventListener('abort', abort); };
    let response: Response;
    try {
      response = await this.transport(url, {
        method: 'DELETE',
        headers: {
          Authorization: `Bearer ${this.token}`,
          ...(expectedEtag ? { 'If-Match': expectedEtag } : {}),
        },
        cache: 'no-store',
        credentials: 'omit',
        signal: controller.signal,
      });
    } catch {
      cleanup();
      if (signal?.aborted) throw new ApiError('aborted', '请求已取消。', 0);
      if (timedOut) throw new ApiError('request_timeout', '本地服务响应超时，请稍后重试。', 0);
      throw asApiError(null);
    }
    let payload: unknown;
    try { payload = await response.json(); }
    catch { throw new ApiError('invalid_response', '本地服务返回了无法读取的图表响应，请重试。', response.ok ? 0 : response.status); }
    finally { cleanup(); }
    if (!response.ok) {
      const error = (payload as { error?: { code?: string; message?: string } })?.error;
      throw new ApiError(error?.code ?? 'diagram_delete_failed', error?.message ?? '未能删除工作区图表，请重试。', response.status);
    }
    return payload as DiagramDeleteResponse;
  }
  diagramRename(
    projectId: string,
    body: { path: string; new_path: string; expected_etag?: string | null },
    signal?: AbortSignal,
  ) {
    return this.request<DiagramRenameResponse>(`${projectPath(projectId)}/diagrams/rename`, body, 'POST', { signal, timeoutMs: 20000 });
  }
  diagramSyncClient(): DiagramSyncClient {
    return createDiagramSyncClient(this);
  }
  projectDiagnostics(projectId: string) { return this.request<unknown>(`${projectPath(projectId)}/diagnostics`); }
  taskChanges(projectId: string, taskId: string, runId?: string | null, signal?: AbortSignal) { return this.request<RegisteredTaskChanges>(`${projectPath(projectId)}/tasks/${encodeURIComponent(taskId)}/changes${runId ? `?${new URLSearchParams({ run: runId })}` : ''}`, undefined, 'GET', { signal }); }
  storageLocations(signal?: AbortSignal) { return this.request<StorageLocations>('/storage', undefined, 'GET', { signal }); }
  localBackups() { return new LocalBackupApi(<T>(path: string, body: unknown, method: 'GET' | 'POST', options?: { signal?: AbortSignal; timeoutMs?: number }) => this.request<T>(path, body, method, options)); }
  openStorageLocation(body: StorageOpenWrite) { return this.request<StorageOpenResult>('/storage/open', body); }
  nativeLoginTerminal(runtime: string, scope: NativeLoginTerminalScope = {}, signal?: AbortSignal) {
    const selected = this.nativeLoginScope(scope); const query = new URLSearchParams();
    if (selected.project_id) query.set('project_id', selected.project_id);
    if (selected.conversation_id) query.set('conversation_id', selected.conversation_id);
    if (selected.instance_id) query.set('instance_id', selected.instance_id);
    const suffix = query.size ? `?${query}` : '';
    return this.request<NativeLoginTerminalPreview>(`/agent-runtimes/${encodeURIComponent(runtime)}/login-terminal${suffix}`, undefined, 'GET', { signal });
  }
  openNativeLoginTerminal(runtime: string, body: NativeLoginTerminalScope & { expected: NativeLoginTerminalPreview }) {
    return this.request<NativeLoginTerminalReceipt>(`/agent-runtimes/${encodeURIComponent(runtime)}/login-terminal`, { ...this.nativeLoginScope(body), expected: body.expected }, 'POST', { timeoutMs: 30000 });
  }
  projectRelocation(projectId: string, commandId?: string | null, signal?: AbortSignal) { return this.request<ProjectRelocationState>(`${projectPath(projectId)}/relocation${commandId ? `?${new URLSearchParams({ command: commandId })}` : ''}`, undefined, 'GET', { signal }); }
  previewProjectRelocation(projectId: string, body: { new_workspace: string }) { return this.request<ProjectRelocationPreview>(`${projectPath(projectId)}/relocation/preview`, body); }
  relocateProject(projectId: string, body: ProjectRelocationWrite) { return this.request<ProjectRelocationView>(`${projectPath(projectId)}/relocation`, body); }
  undoProjectRelocation(projectId: string, body: { command_id: string }) { return this.request<ProjectRelocationView>(`${projectPath(projectId)}/relocation/undo`, body); }
  usagePricing(projectId: string, signal?: AbortSignal) { return this.request<UsagePricingView>(`${projectPath(projectId)}/usage-pricing`, undefined, 'GET', { signal }); }
  setUsagePricing(projectId: string, body: UsagePricingWrite) { return this.request<UsagePricingView>(`${projectPath(projectId)}/usage-pricing`, body, 'PUT'); }
  uiDrafts(projectId: string) { return this.request<DraftSnapshot>(`${projectPath(projectId)}/ui-drafts`); }
  saveUiDraft(projectId: string, body: DraftWrite) { return this.request<DraftReceipt>(`${projectPath(projectId)}/ui-drafts`, body, 'PUT'); }
  async workspaceFile(projectId: string, path: string, signal?: AbortSignal): Promise<WorkspaceFileSnapshot> {
    let response: Response;
    try { response = await this.transport(`${this.baseUrl}${this.scopedPath(`${projectPath(projectId)}/workspace-file?${new URLSearchParams({ path })}`)}`, { headers: { Authorization: `Bearer ${this.token}` }, cache: 'no-store', credentials: 'omit', signal }); }
    catch { throw asApiError(null); }
    if (!response.ok) {
      const payload = await response.json().catch(() => null) as { error?: { code?: string; message?: string } } | null;
      throw new ApiError(payload?.error?.code ?? 'workspace_file_failed', payload?.error?.message ?? '工作区文件未能读取，请重试。', response.status);
    }
    const storedPath = response.headers.get('x-prismlab-file-path'); const name = response.headers.get('x-prismlab-file-name');
    const length = response.headers.get('content-length'); const readAt = response.headers.get('x-prismlab-read-at-ms');
    if (!storedPath || !name || !length || !/^\d+$/.test(length) || !readAt || !/^\d+$/.test(readAt)) throw new ApiError('workspace_file_response_invalid', '文件读取信息不完整，请重新读取。', 422);
    let filePath: string; let fileName: string;
    try { filePath = decodeURIComponent(storedPath); fileName = decodeURIComponent(name); } catch { throw new ApiError('workspace_file_response_invalid', '文件路径无法解析，请重新读取。', 422); }
    let blob: Blob; try { blob = await response.blob(); } catch { throw asApiError(null); }
    if (BigInt(length) !== BigInt(blob.size)) throw new ApiError('workspace_file_incomplete', '文件内容未完整读取，请重试。', 422);
    return { path: filePath, file_name: fileName, byte_length: length, read_at_ms: readAt, media_type: response.headers.get('content-type') ?? 'application/octet-stream', blob };
  }
  teamOverview(projectId: string) { return this.request<TeamOverview>(`${projectPath(projectId)}/team-overview`); }
  /** The executors this conversation's coordinator can delegate to now, with each member's load. */
  team(projectId: string) { return this.request<Team>(`${projectPath(projectId)}/team`); }
  teamEnabled(projectId: string) { return this.request<TeamEnabledState>(`${projectPath(projectId)}/team/enabled`); }
  setTeamEnabled(projectId: string, body: { command_id: string; enabled: boolean }) { return this.request<TeamEnabledState>(`${projectPath(projectId)}/team/enabled`, body, 'PUT'); }
  /** Registers a ready-to-run assistant for each verified local Agent the conversation has none of. Starts nothing. */
  /** Starts a readiness check (one short real turn) of the named members, or with none named of every member not known to work. Answers at once; the roster lists them as `checking`. */
  setParallelLimit(projectId: string, body: { command_id: string; limit: number | null }) { return this.request<{ team: Team }>(`${projectPath(projectId)}/team/parallel-limit`, body, 'PUT'); }
  /** Seconds (0 off, null default) a coordinator turn of executor returns waits for more while other members work. */
  setReturnGather(projectId: string, body: { command_id: string; seconds: number | null }) { return this.request<{ team: Team }>(`${projectPath(projectId)}/team/return-gather`, body, 'PUT'); }
  /** Which of a member's models the project assistant may choose from per task; null (or nothing ticked) turns it off. */
  setModelChoice(projectId: string, body: { command_id: string; instance_id: string; choice: ModelChoice | null }) { return this.request<{ team: Team }>(`${projectPath(projectId)}/team/model-choice`, body, 'PUT'); }
  checkTeam(projectId: string, body: { instance_ids?: string[] }) { return this.request<{ started: string[]; team: Team }>(`${projectPath(projectId)}/team/check`, body); }
  /** Runs only each member's own login status command (no model request); results arrive in the roster. */
  teamLogin(projectId: string) { return this.request<{ started: string[]; team: Team }>(`${projectPath(projectId)}/team/login`, {}); }
  assembleTeam(projectId: string, body: { command_id: string }) { return this.request<{ added: string[]; team: Team }>(`${projectPath(projectId)}/team/assemble`, body); }
  enableTeamRuntime(id: string, body: { command_id: string; runtime: string }) { return this.request<{ instance: AgentInstance; created: boolean; team: TeamOverview }>(`${projectPath(id)}/team/enable`, body); }
  conversationTeamPreferences(projectId: string) { return this.request<ConversationTeamPreferencesView>(`${projectPath(projectId)}/team/preferences`); }
  saveConversationTeamPreferences(projectId: string, body: { scope: 'global' | 'custom'; preferences?: TeamPreferences | null }) { return this.request<ConversationTeamPreferencesView>(`${projectPath(projectId)}/team/preferences`, body, 'PUT'); }
  openScratchProject(body: { command_id: string; create_conversation?: boolean; name?: string }) { return this.request<ScratchProjectResult>('/projects/scratch', body); }
  createConversation(projectId: string, body: { command_id: string; name: string }) { return this.request<ConversationSummary>(`${projectPath(projectId)}/conversations`, body); }
  forkConversation(
    projectId: string,
    conversationId: string,
    body: { command_id: string; name?: string; source_message_id?: string; source_label?: string },
  ) {
    return this.request<ConversationSummary>(
      `${projectPath(projectId)}/conversations/${encodeURIComponent(conversationId)}/fork`,
      body,
    );
  }
  renameConversation(projectId: string, conversationId: string, body: { command_id: string; name: string }) { return this.request<ConversationSummary>(`${projectPath(projectId)}/conversations/${encodeURIComponent(conversationId)}/rename`, body); }
  async deleteConversation(projectId: string, conversationId: string): Promise<{ deleted: boolean; project_id: string; conversation_id: string; remaining_conversation_ids: string[] }> {
    const url = `${this.baseUrl}${this.scopedPath(`${projectPath(projectId)}/conversations/${encodeURIComponent(conversationId)}`)}`;
    const controller = new AbortController();
    let timedOut = false;
    const timeout = window.setTimeout(() => {
      timedOut = true;
      controller.abort();
    }, 12000);
    let response: Response;
    try {
      response = await this.transport(url, {
        method: 'DELETE',
        headers: { Authorization: `Bearer ${this.token}` },
        cache: 'no-store',
        credentials: 'omit',
        signal: controller.signal,
      });
    } catch {
      window.clearTimeout(timeout);
      if (timedOut) throw new ApiError('request_timeout', '删除超时，请重试', 0);
      throw asApiError(null);
    }
    let payload: unknown;
    try { payload = await response.json(); }
    catch { throw new ApiError('invalid_response', '删除失败，请刷新后重试', response.ok ? 0 : response.status); }
    finally { window.clearTimeout(timeout); }
    if (!response.ok) {
      const error = (payload as { error?: { code?: string; message?: string } })?.error;
      throw new ApiError(error?.code ?? 'request_failed', error?.message ?? '删除失败，请重试', response.status);
    }
    const result = payload as { deleted?: unknown; project_id?: unknown; conversation_id?: unknown; remaining_conversation_ids?: unknown };
    if (result?.deleted !== true || !Array.isArray(result.remaining_conversation_ids)) {
      throw new ApiError('delete_conversation_unconfirmed', '删除失败，请重试', response.status);
    }
    return result as { deleted: boolean; project_id: string; conversation_id: string; remaining_conversation_ids: string[] };
  }
  setConversationFlags(projectId: string, conversationId: string, body: { pinned?: boolean; archived?: boolean }) { return this.request<{ conversation_id: string; pinned: boolean; archived: boolean }>(`${projectPath(projectId)}/conversations/${encodeURIComponent(conversationId)}/flags`, body, 'PUT'); }
  openConversation(projectId: string, conversationId: string, body: { command_id: string }) { return this.request<ProjectSnapshot>(`${projectPath(projectId)}/conversations/${encodeURIComponent(conversationId)}/open`, body); }
  publishedMaterials(projectId: string) { return this.request<{ items: PublishedMaterial[] }>(`${projectPath(projectId)}/published-materials`); }
  publishMaterial(projectId: string, materialId: string, body: { command_id: string; version: string }) { return this.request<PublishedMaterial>(`${materialPath(projectId, materialId)}/publish`, body); }
  importMaterial(projectId: string, body: { command_id: string; publication_id: string; material_id: string }) { return this.request<MaterialView>(`${projectPath(projectId)}/material-imports`, body); }
  knowledge(projectId: string) { return new ProjectKnowledgeApi(<T>(path: string, body: unknown, method: 'GET' | 'POST') => this.request<T>(`${projectPath(projectId)}/conventions${path}`, body, method)); }
  experimentLedger(projectId: string) { return new ExperimentLedgerApi(<T>(path: string, body: unknown, method: 'GET' | 'POST') => this.request<T>(`${projectPath(projectId)}${path}`, body, method)); }
  independentReview(projectId: string) { return new IndependentReviewApi(<T>(path: string, body: unknown, method: 'GET' | 'POST') => this.request<T>(`${projectPath(projectId)}${path}`, body, method)); }
  materialComments(projectId: string) { return new MaterialCommentsApi(<T>(path: string, body: unknown, method: 'GET' | 'POST') => this.request<T>(`${projectPath(projectId)}${path}`, body, method)); }
  materials(projectId: string, after?: string, limit?: number) { return this.request<MaterialPage>(`${materialPath(projectId)}${materialPageQuery(after, limit)}`); }
  material(projectId: string, id: string, version?: string) { return this.request<MaterialView>(`${materialPath(projectId, id)}${version === undefined ? '' : `?version=${encodeURIComponent(version)}`}`); }
  materialTextExcerpt(projectId: string, id: string, version: string, request: TextExcerptRequest, signal?: AbortSignal) {
    return this.request<TextExcerpt>(`${materialPath(projectId, id)}/excerpt`, { version, ...request }, 'POST', { signal });
  }
  materialPdfExcerpt(projectId: string, id: string, version: string, request: PdfExcerptRequest, signal?: AbortSignal) {
    return this.request<PdfExcerpt>(`${materialPath(projectId, id)}/pdf-excerpt`, { version, ...request }, 'POST', { signal, timeoutMs: 20000 });
  }
  resolveMaterialEvidence(projectId: string, reference: MaterialEvidenceRef, signal?: AbortSignal) {
    return this.request<{ reference: MaterialEvidenceRef; text: string }>(`${materialPath(projectId)}/evidence/resolve`, { reference }, 'POST', { signal, timeoutMs: 20000 });
  }
  materialEvidenceHistory(projectId: string, materialId: string, version: string, after?: string | null, signal?: AbortSignal) {
    const parameters = new URLSearchParams({ material_id: materialId, version, limit: '20' });
    if (after) parameters.set('after', after);
    return this.request<{ items: import('./evidence/types').PreparedEvidence[]; next_after: string | null }>(`${projectPath(projectId)}/materials/evidence?${parameters}`, undefined, 'GET', { signal });
  }
  materialVersions(projectId: string, id: string, after?: string, limit?: number) { return this.request<MaterialPage>(`${materialPath(projectId, id)}/versions${materialPageQuery(after, limit)}`); }
  createMaterial(projectId: string, body: MaterialCreate) { return this.request<MaterialView>(materialPath(projectId), body); }
  updateMaterial(projectId: string, id: string, body: MaterialUpdate) { return this.request<MaterialView>(materialPath(projectId, id), body, 'PUT'); }
  taskMaterials(projectId: string, taskId: string, after?: string, limit?: number) { return this.request<TaskMaterials>(`${projectPath(projectId)}/tasks/${encodeURIComponent(taskId)}/materials${materialPageQuery(after, limit)}`); }
  runMaterials(projectId: string, taskId: string, runId: string, query: RunMaterialsQuery = {}) {
    const params = new URLSearchParams(); for (const [key, value] of Object.entries(query)) if (value !== undefined) params.set(key, String(value));
    return this.request<RunMaterials>(`${projectPath(projectId)}/tasks/${encodeURIComponent(taskId)}/runs/${encodeURIComponent(runId)}/materials${params.size ? `?${params}` : ''}`);
  }
  setTaskMaterials(projectId: string, taskId: string, body: TaskMaterialsWrite) { return this.request<TaskMaterials>(`${projectPath(projectId)}/tasks/${encodeURIComponent(taskId)}/materials`, body, 'PUT'); }
  /** Immutable snapshot bytes. A caller signal cancels previews/downloads; credentials never enter their URL. */
  async materialContent(projectId: string, id: string, version: string, signal?: AbortSignal): Promise<Blob> {
    return this.content(`${materialPath(projectId, id)}/content?version=${encodeURIComponent(version)}`, signal);
  }
  publishedMaterialContent(projectId: string, publicationId: string, signal?: AbortSignal): Promise<Blob> {
    return this.content(`${projectPath(projectId)}/published-materials/${encodeURIComponent(publicationId)}/content`, signal);
  }
  private async content(path: string, signal?: AbortSignal): Promise<Blob> {
    let response: Response;
    const url = `${this.baseUrl}${this.scopedPath(path)}`;
    try {
      response = await this.transport(url, {
        method: 'GET', headers: { Authorization: `Bearer ${this.token}` }, cache: 'no-store', credentials: 'omit', signal,
      });
    } catch { throw asApiError(null); }
    if (!response.ok) {
      let payload: unknown = null;
      try { payload = await response.json(); } catch { /* The HTTP status still identifies the failed read. */ }
      const error = (payload as { error?: { code?: string; message?: string } } | null)?.error;
      throw new ApiError(error?.code ?? 'request_failed', error?.message ?? '未能读取这个成果版本，请重试。', response.status);
    }
    try { return await response.blob(); } catch { throw asApiError(null); }
  }
  templates() { return this.request<{ items: TemplateView[] }>('/templates'); }
  resources() { return this.request<{ items: ResourceView[] }>('/agent-config/resources'); }
  onDemandResources() { return this.request<{ items: OnDemandResource[] }>('/agent-config/resources/on-demand'); }
  resourceExtensions() { return new ResourceApi(<T>(path: string, body?: unknown, method = 'POST', timeoutMs?: number) => this.request<T>(`/agent-config/resources${path}`, body, method, { timeoutMs })); }
  localResources() { return this.request<LocalResourceInventory>('/agent-config/resources/local'); }
  previewLocalResource(body: { local_id: string; resource_id: string; name: string }) { return this.request<LocalResourcePreview>('/agent-config/resources/local/preview', body); }
  importLocalResource(body: LocalResourceImport) { return this.request<ResourceReceipt>('/agent-config/resources/local/import', body); }
  putResource(id: string, body: ResourceWrite) { return this.request<ResourceReceipt>(`/agent-config/resources/${encodeURIComponent(id)}`, body, 'PUT'); }
  deleteResource(id: string, body: ResourceDelete) { return this.request<ResourceReceipt>(`/agent-config/resources/${encodeURIComponent(id)}/delete`, body); }
  builtinResources() { return this.request<BuiltinCatalog>('/agent-config/resources/builtin'); }
  builtinSkillText(id: string, file: string) { return this.request<{ id: string; name: string; file: string; text: string }>(`/agent-config/resources/builtin/skills/${encodeURIComponent(id)}?file=${encodeURIComponent(file)}`); }
  /** `skill`: offered to Agents on demand or not. `mcp`: a saved definition Agents may call through the Lab or not. */
  routeResource(id: string, kind: 'skill' | 'mcp', enabled: boolean) { return this.request<ResourceRouting>(`/agent-config/resources/routing/${encodeURIComponent(id)}`, { kind, enabled }, 'PUT'); }
  resourceRouting() { return this.request<ResourceRouting>('/agent-config/resources/routing'); }
  /** Whether Lab sessions start without the MCP servers of the Agent's own configuration (Claude Code and Codex). */
  routeNativeMcp(onDemand: boolean) { return this.request<ResourceRouting>('/agent-config/resources/routing', { native_mcp_on_demand: onDemand }, 'PUT'); }
  /** Starts or reaches the saved MCP server once and lists its tools; a first start can take a minute. */
  checkMcp(id: string) { return this.request<McpCheck>(`/agent-config/resources/${encodeURIComponent(id)}/check`, {}, 'POST', { timeoutMs: 70000 }); }
  resourceOperation(commandId: string) { return this.request<ResourceReceipt>(`/agent-config/resources/operations/${encodeURIComponent(commandId)}`); }
  template(id: string, version?: string) { return this.request<TemplateView>(`/templates/${encodeURIComponent(id)}${version ? `?version=${encodeURIComponent(version)}` : ''}`); }
  createTemplate(body: TemplateCreate) { return this.request<TemplateView>('/templates', body); }
  updateTemplate(id: string, body: TemplateUpdate) { return this.request<TemplateView>(`/templates/${encodeURIComponent(id)}`, body, 'PUT'); }
  copyTemplate(id: string, body: { command_id: string; expected_version: string; new_template_id: string; name: string }) { return this.request<TemplateView>(`/templates/${encodeURIComponent(id)}/copy`, body); }
  plans(projectId: string) { return this.request<{ items: PlanView[] }>(`${projectPath(projectId)}/plans`); }
  plan(projectId: string, id: string) { return this.request<PlanView>(`${projectPath(projectId)}/plans/${encodeURIComponent(id)}`); }
  createPlan(projectId: string, body: PlanCreate) { return this.request<PlanView>(`${projectPath(projectId)}/plans`, body); }
  updatePlan(projectId: string, id: string, body: PlanUpdate) { return this.request<PlanView>(`${projectPath(projectId)}/plans/${encodeURIComponent(id)}`, body, 'PUT'); }
  materializePlan(projectId: string, id: string, body: { command_id: string; expected_version: string; rule_refs?: Record<string, { rule_id: string; version: string }>; rule_exception?: boolean }) { return this.request<PlanView>(`${projectPath(projectId)}/plans/${encodeURIComponent(id)}/materialize`, body); }
  executionPreview(id: string, instanceId: string, revision: number) { return this.request<ExecutionPreview>(`${this.taskPath()}/${encodeURIComponent(id)}/execution-preview?instance_id=${encodeURIComponent(instanceId)}&revision=${revision}`); }
  grantRunBudget(id: string, runId: string, body: RunBudgetWrite) { return this.request<CommandResponse>(`${this.taskPath()}/${encodeURIComponent(id)}/runs/${encodeURIComponent(runId)}/budget`, body); }
  dispatchRules(projectId: string) { return this.request<{ items: DispatchRule[] }>(`${projectPath(projectId)}/dispatch-rules`); }
  ruleEnforcement(projectId: string) { return this.request<{ version: string; enabled: boolean }>(`${projectPath(projectId)}/rule-enforcement`); }
  setRuleEnforcement(projectId: string, body: { command_id: string; expected_version: string; enabled: boolean }) { return this.request<{ version: string; enabled: boolean }>(`${projectPath(projectId)}/rule-enforcement`, body, 'PUT'); }
  saveDispatchRule(projectId: string, ruleId: string, body: DispatchRuleWrite) { return this.request<DispatchRule>(`${projectPath(projectId)}/dispatch-rules/${encodeURIComponent(ruleId)}`, body, 'PUT'); }
  taskExecutionPolicy(taskId: string) { return this.request<ExecutionPolicyState>(`${this.taskPath()}/${encodeURIComponent(taskId)}/execution-policy`); }
  setTaskExecutionPolicy(taskId: string, body: ExecutionPolicyWrite) { return this.request<CommandResponse & { policy: TaskExecutionPolicy }>(`${this.taskPath()}/${encodeURIComponent(taskId)}/execution-policy`, body); }
  dispatchRulePreview(taskId: string, body: { revision: number; instance_id?: string }) { return this.request<DispatchRulePreview>(`${this.taskPath()}/${encodeURIComponent(taskId)}/dispatch-preview`, body); }
  dispatchByRule(taskId: string, body: GovernedDispatchWrite) { return this.request<DispatchResponse>(`${this.taskPath()}/${encodeURIComponent(taskId)}/dispatch-by-rule`, body); }
  runSideEffectChecks(taskId: string, runId: string) { return this.request<{ items: RunSideEffectCheck[] }>(`${this.taskPath()}/${encodeURIComponent(taskId)}/runs/${encodeURIComponent(runId)}/side-effect-checks`); }
  recordRunSideEffectCheck(taskId: string, runId: string, body: SideEffectCheckWrite) { return this.request<CommandResponse & { check: RunSideEffectCheck }>(`${this.taskPath()}/${encodeURIComponent(taskId)}/runs/${encodeURIComponent(runId)}/side-effect-checks`, body); }
  revokeGovernedAuthorization(taskId: string, authorizationId: string, body: AuthorizationRevokeWrite) { return this.request<CommandResponse>(`${this.taskPath()}/${encodeURIComponent(taskId)}/authorizations/${encodeURIComponent(authorizationId)}/revoke`, body); }
  service() { return this.request<ServiceSnapshot>('/service'); }
  appUpdate(signal?: AbortSignal) { return this.request<AppUpdateView>('/app/update', undefined, 'GET', { signal }); }
  checkAppUpdate(signal?: AbortSignal) { return this.request<AppUpdateView>('/app/update/check', {}, 'POST', { signal, timeoutMs: 20000 }); }
  downloadAppUpdate() { return this.request<AppUpdateView>('/app/update/download', {}, 'POST', { timeoutMs: 20000 }); }
  installAppUpdate() { return this.request<AppUpdateInstallResult>('/app/update/install', {}, 'POST', { timeoutMs: 20000 }); }
  openAppUpdateDownload() { return this.request<AppUpdateOpenDownloadResult>('/app/update/open-download', {}, 'POST', { timeoutMs: 15000 }); }
  publishHtmlSandbox(html: string, title?: string, signal?: AbortSignal): Promise<HtmlSandboxPublishResponse> {
    return this.request<HtmlSandboxPublishResponse>('/html-sandbox', { html, title }, 'POST', { signal });
  }
  shutdown(body: ShutdownWrite) { return this.request<ServiceSnapshot>('/service/shutdown', body); }
  retryShutdown(commandId: string, body: ShutdownRetry) { return this.request<ServiceSnapshot>(`/service/shutdown/${encodeURIComponent(commandId)}/retry`, body); }
  finishShutdown(commandId: string, body: ShutdownFinish) { return this.request<ServiceSnapshot>(`/service/shutdown/${encodeURIComponent(commandId)}/finish`, body); }
  workspace(): Promise<Workspace> {
    if (!this.projectId) return this.request<Workspace>('/workspace');
    return this.project(this.projectId).then(project => ({ project_id: project.project_id, workspace: project.workspace, ...(project.conversation_id ? { conversation_id: project.conversation_id, conversation_name: project.conversation_name } : {}), capabilities: { task_editing: true, agent_execution: true, coordinator_chat: true } }));
  }
  private taskPath() { return this.projectId ? `${projectPath(this.projectId)}/task-records` : '/tasks'; }
  tasks(after?: string | null) { return this.request<Page<TaskSummary>>(`${this.taskPath()}${query(after)}`); }
  task(id: string) { return this.request<TaskDetail>(`${this.taskPath()}/${encodeURIComponent(id)}`); }
  audit(id: string, after?: string | null) { return this.request<Page<Audit>>(`${this.taskPath()}/${encodeURIComponent(id)}/audit${query(after)}`); }
  sessions(after?: string | null) { return this.request<Page<SessionSummary>>(`${this.projectId ? projectPath(this.projectId) : ''}/sessions${query(after)}`); }
  coordinatorProcessResources(projectId: string, signal?: AbortSignal) { return this.request<ProcessResourceView>(`${projectPath(projectId)}/process-resources`, undefined, 'GET', { signal }); }
  runProcessResources(projectId: string, taskId: string, runId: string, signal?: AbortSignal) { return this.request<ProcessResourceView>(`${projectPath(projectId)}/tasks/${encodeURIComponent(taskId)}/runs/${encodeURIComponent(runId)}/process-resources`, undefined, 'GET', { signal }); }
  coordinatorNativeBackground(projectId: string, signal?: AbortSignal) { return this.request<NativeBackgroundView>(`${projectPath(projectId)}/native-background`, undefined, 'GET', { signal }); }
  runNativeBackground(projectId: string, taskId: string, runId: string, signal?: AbortSignal) { return this.request<NativeBackgroundView>(`${projectPath(projectId)}/tasks/${encodeURIComponent(taskId)}/runs/${encodeURIComponent(runId)}/native-background`, undefined, 'GET', { signal }); }
  coordinatorNativeQuota(projectId: string, signal?: AbortSignal) { return this.request<NativeQuotaView>(`${projectPath(projectId)}/native-quota`, undefined, 'GET', { signal }); }
  runNativeQuota(projectId: string, taskId: string, runId: string, signal?: AbortSignal) { return this.request<NativeQuotaView>(`${projectPath(projectId)}/tasks/${encodeURIComponent(taskId)}/runs/${encodeURIComponent(runId)}/native-quota`, undefined, 'GET', { signal }); }
  create(body: CreateTask) { return this.request<CommandResponse>(this.taskPath(), body); }
  command(id: string, body: TaskCommand) { return this.request<CommandResponse>(`${this.taskPath()}/${encodeURIComponent(id)}/commands`, body); }
  dispatchTask(id: string, body: DispatchWrite) { return this.request<DispatchResponse>(`${this.taskPath()}/${encodeURIComponent(id)}/dispatch`, body); }
  deliverRevision(id: string, body: RevisionDeliveryWrite) { return this.request<DispatchResponse>(`${this.taskPath()}/${encodeURIComponent(id)}/revision-delivery`, body); }
  reviewTask(id: string, body: ReviewWrite) { return this.request<CommandResponse>(`${this.taskPath()}/${encodeURIComponent(id)}/review`, body); }
  projects(options?: { includeConversations?: boolean }) {
    return this.request<{ items: Project[] }>(
      options?.includeConversations ? '/projects?include=conversations' : '/projects',
    );
  }
  directoryPickerSupport() { return this.request<{ supported: boolean }>('/directory-picker', undefined, 'GET'); }
  startDirectoryPicker(body: { request_id: string }) { return this.request<DirectoryPickerResult>('/directory-picker', body); }
  directoryPicker(requestId: string) { return this.request<DirectoryPickerResult>(`/directory-picker/${encodeURIComponent(requestId)}`, undefined, 'GET'); }
  registerProject(body: { command_id: string; workspace: string; name: string }) { return this.request<Project>('/projects', body); }
  createProject(body: ProjectCreateWrite) { return this.request<ProjectCreateResult>('/projects/create', body); }
  reconcileProjectCreation(originalCommand: string, body: { command_id: string; expected_workspace: string; confirm_existing: true }) { return this.request<ProjectCreateResult>(`/projects/create/${encodeURIComponent(originalCommand)}/reconcile`, body); }
  openProject(id: string, body: { command_id: string }) { return this.request<ProjectSnapshot>(`${projectPath(id)}/open`, body); }
  project(id: string) { return this.request<ProjectSnapshot>(projectPath(id)); }
  instances(id: string) { return this.request<{ items: AgentInstance[] }>(`${projectPath(id)}/instances`); }
  saveInstance(id: string, instanceId: string, body: InstanceWrite) { return this.request<AgentInstance>(`${projectPath(id)}/instances/${encodeURIComponent(instanceId)}`, body, 'PUT'); }
  selectCoordinator(id: string, body: CoordinatorWrite) { return this.request<ProjectSnapshot>(`${projectPath(id)}/coordinator`, body); }
  previewCoordinator(id: string, body: CoordinatorSelection) { return this.request<CoordinatorPreview>(`${projectPath(id)}/coordinator/preview`, body); }
  authorize(id: string, body: AuthorizationWrite) { return this.request<ProjectSnapshot>(`${projectPath(id)}/authorize`, body); }
  messages(id: string, after?: string | null) { return this.request<Page<Message>>(`${projectPath(id)}/messages${query(after)}`); }
  sendMessage(id: string, body: MessageWrite) { return this.request<ProjectSnapshot>(`${projectPath(id)}/messages`, body, 'POST', body.evidence_refs?.length ? { timeoutMs: 140000 } : undefined); }
  queueCurrentMessageNext(id: string, messageId: string, body: { command_id: string; expected_version: string }) { return this.request<ProjectSnapshot>(`${projectPath(id)}/messages/${encodeURIComponent(messageId)}/next`, body); }
  scheduledChecks(id: string, taskId: string, runId?: string) { return this.request<import('./execution/scheduledCheckTypes').ScheduledCheckOverview>(`${projectPath(id)}/tasks/${encodeURIComponent(taskId)}/checks${runId ? `?run=${encodeURIComponent(runId)}` : ''}`); }
  scheduleTaskCheck(id: string, taskId: string, body: import('./execution/scheduledCheckTypes').ScheduledCheckWrite) { return this.request<import('./execution/scheduledCheckTypes').ScheduledCheckReceipt>(`${projectPath(id)}/tasks/${encodeURIComponent(taskId)}/checks`, body); }
  cancelTaskCheck(id: string, taskId: string, checkId: string, body: { command_id: string; expected_version: string }) { return this.request<import('./execution/scheduledCheckTypes').ScheduledCheckReceipt>(`${projectPath(id)}/tasks/${encodeURIComponent(taskId)}/checks/${encodeURIComponent(checkId)}/cancel`, body); }
  redeliverTurn(id: string, turnId: string, body: { command_id: string; expected_version: string }) { return this.request<ProjectSnapshot>(`${projectPath(id)}/turns/${encodeURIComponent(turnId)}/redeliver`, body); }
  controlProject(id: string, body: ControlWrite) { return this.request<ProjectSnapshot>(`${projectPath(id)}/control`, body); }
  coordinatorWakeup(id: string, body: CoordinatorWakeupWrite) { return this.request<ProjectSnapshot>(`${projectPath(id)}/coordinator-wakeup`, body); }
  recoverProject(id: string, body: RecoveryWrite) { return this.request<ProjectSnapshot>(`${projectPath(id)}/recovery`, body); }
  recoverSession(id: string, body: SessionRecoveryWrite) { return this.request<ProjectSnapshot>(`${projectPath(id)}/session-recovery`, body); }
  workers(id: string) { return this.request<{ items: WorkerCard[] }>(`${projectPath(id)}/tasks`); }
  workerMessages(id: string, taskId: string, after?: string | null) { return this.request<Page<Message>>(`${projectPath(id)}/tasks/${encodeURIComponent(taskId)}/messages${query(after)}`); }
  /** Read-only execution feed (API.md §3–5); the chat no longer pages `messages` for display. */
  feed(id: string, query: FeedQuery) { return this.request<FeedResponse>(feedPath(id, query)); }
  activity(id: string, activityId: string) { return this.request<ActivityDetail>(activityPath(id, activityId)); }
  activityDetail(id: string, activityId: string, detailId: string) { return this.request<ActivityDetailText>(activityDetailPath(id, activityId, detailId)); }
  /**
   * Push invalidations for the feed (API.md §9), read with `fetch` so the token stays in the Authorization header
   * (EventSource cannot send it). Long-lived: the caller's signal is the only abort, there is no request timeout.
   */
  async feedStream(id: string, { lastEventId, signal }: FeedStreamOpen): Promise<ReadableStream<Uint8Array>> {
    let response: Response;
    const url = `${this.baseUrl}${this.scopedPath(feedStreamPath(id))}`;
    try {
      response = await this.transport(url, {
        method: 'GET',
        headers: { Authorization: `Bearer ${this.token}`, Accept: 'text/event-stream', ...(lastEventId ? { 'Last-Event-ID': lastEventId } : {}) },
        cache: 'no-store', credentials: 'omit', signal,
      });
    } catch { throw asApiError(null); }
    if (!response.ok) {
      let payload: unknown = null;
      try { payload = await response.json(); } catch { /* the status still classifies the refusal */ }
      const error = (payload as { error?: { code?: string; message?: string } } | null)?.error;
      throw new ApiError(error?.code ?? 'request_failed', error?.message ?? '推送连接未建立，页面继续按间隔读取。', response.status);
    }
    if (!response.body || !(response.headers.get('content-type') ?? '').startsWith('text/event-stream')) {
      void response.body?.cancel().catch(() => undefined);
      throw new ApiError('invalid_response', '本地服务返回了无法读取的推送响应。', 0);
    }
    return response.body;
  }
  sendWorkerMessage(id: string, taskId: string, body: { command_id: string; run_id: string; text: string; timing?: import('./chat/types').MessageTiming; current_turn?: import('./chat/types').CurrentTurnBinding }) { return this.request<ProjectSnapshot>(`${projectPath(id)}/tasks/${encodeURIComponent(taskId)}/messages`, body); }
  answer(id: string, questionId: string, body: { command_id: string } & ({ text: string } | { cancel: true })) { return this.request<ProjectSnapshot>(`${projectPath(id)}/questions/${encodeURIComponent(questionId)}/answer`, body); }
  decide(id: string, approvalId: string, body: ApprovalWrite) {
    return this.request<ProjectSnapshot>(`${projectPath(id)}/approvals/${encodeURIComponent(approvalId)}`, body);
  }
  askSideQuestion(id: string, body: SideQuestionWrite) {
    return this.request<ProjectSnapshot>(`${projectPath(id)}/side-questions`, body);
  }
  async listTimeTravel(id: string, signal?: AbortSignal): Promise<{ currentRevision: number; entries: import('./files/TimeTravelPanel').TimeTravelEntry[] }> {
    const raw = await this.request<{ current_revision: number; entries: import('./files/TimeTravelPanel').RustTimeTravelEntryPayload[] }>(`${projectPath(id)}/time-travel`, undefined, 'GET', { signal });
    const { fromRustTimeTravelEntry } = await import('./files/TimeTravelPanel');
    return { currentRevision: raw.current_revision, entries: raw.entries.map(fromRustTimeTravelEntry) };
  }
  async captureTimeTravelSnapshot(id: string, body: { label: string; conversationId?: string | null; turnId?: string | null }): Promise<{ currentRevision: number; entry: import('./files/TimeTravelPanel').TimeTravelEntry }> {
    const raw = await this.request<{ current_revision: number; entry: import('./files/TimeTravelPanel').RustTimeTravelEntryPayload }>(`${projectPath(id)}/time-travel/snapshot`, {
      label: body.label,
      conversation_id: body.conversationId ?? null,
      turn_id: body.turnId ?? null,
    });
    const { fromRustTimeTravelEntry } = await import('./files/TimeTravelPanel');
    return { currentRevision: raw.current_revision, entry: fromRustTimeTravelEntry(raw.entry) };
  }
  async previewTimeTravelRestore(id: string, snapshotId: string, conversationId?: string | null): Promise<import('./files/TimeTravelPanel').RestorePreview> {
    const raw = await this.request<import('./files/TimeTravelPanel').RustRestorePreviewPayload>(`${projectPath(id)}/time-travel/preview`, {
      snapshot_id: snapshotId,
      conversation_id: conversationId ?? null,
    });
    const { fromRustRestorePreview } = await import('./files/TimeTravelPanel');
    return fromRustRestorePreview(raw);
  }
  async applyTimeTravelRestore(id: string, request: import('./files/TimeTravelPanel').RestoreRequest, conversationId?: string | null): Promise<import('./files/TimeTravelPanel').RestoreReceipt> {
    const { fromRustRestoreReceipt, toRustRestoreRequestPayload } = await import('./files/TimeTravelPanel');
    const raw = await this.request<import('./files/TimeTravelPanel').RustRestoreReceiptPayload>(`${projectPath(id)}/time-travel/restore`, {
      ...toRustRestoreRequestPayload(request),
      conversation_id: conversationId ?? null,
    });
    return fromRustRestoreReceipt(raw);
  }
  agentRuntimes(options?: { refresh?: boolean }) {
    if (options?.refresh) notifyRuntimeCatalogInvalidated();
    const path = options?.refresh ? '/agent-runtimes?refresh=1' : '/agent-runtimes';
    // A cold scan checks every catalog Agent and takes seconds; panels that mount together
    // share one request instead of starting parallel scans that each outlast the timeout.
    const key = `${this.baseUrl}\n${this.token}\n${this.scopedPath(path)}`;
    const pending = runtimeCatalogRequests.get(key);
    if (pending) return pending;
    const request = this.request<RuntimeCatalog>(path, undefined, 'GET', { timeoutMs: RUNTIME_CATALOG_TIMEOUT_MS })
      .finally(() => runtimeCatalogRequests.delete(key));
    runtimeCatalogRequests.set(key, request);
    return request;
  }
  serviceConcurrency(signal?: AbortSignal) { return this.request<import('./chat/concurrency').ServiceConcurrencySnapshot>('/service/concurrency', undefined, 'GET', { signal }); }
  setServiceConcurrency(body: { command_id: string; expected_version: string; limits: import('./chat/concurrency').ServiceConcurrencyLimits }) { return this.request<import('./chat/concurrency').ServiceConcurrencySnapshot>('/service/concurrency', body, 'PUT'); }
  /** Each status command has its own 15 s limit and they run side by side. */
  agentRuntimeLogin(body: { runtimes: string[]; project_id?: string }) { return this.request<{ items: NativeRuntimeLogin[] }>('/agent-runtimes/login-status', body, 'POST', { timeoutMs: 25000 }); }
  /** The service verifies the file before saving it; a refusal carries its own reason. Other panels re-read detection afterwards. */
  async setAgentRuntimeExecutablePath(runtime: string, path: string) {
    const receipt = await this.request<RuntimeExecutablePathReceipt>(`/agent-runtimes/${encodeURIComponent(runtime)}/executable-path`, { path }, 'POST', { timeoutMs: 20000 });
    notifyRuntimeCatalogInvalidated();
    return receipt;
  }
  async clearAgentRuntimeExecutablePath(runtime: string) {
    const receipt = await this.request<RuntimeExecutablePathReceipt>(`/agent-runtimes/${encodeURIComponent(runtime)}/executable-path`, {}, 'DELETE');
    notifyRuntimeCatalogInvalidated();
    return receipt;
  }
  /** Runs the found executable's `--version` once (hidden window, 5 s limit); only on an explicit user request. */
  checkAgentRuntimeVersion(runtime: string) { return this.request<RuntimeVersionCheck>(`/agent-runtimes/${encodeURIComponent(runtime)}/version`, {}, 'POST', { timeoutMs: 20000 }); }
  agentModels(projectId: string, runtime: string, instanceId?: string) { return this.request<import('./chat/nativeModels').NativeModelCatalog>(`${projectPath(projectId)}/agent-models/${encodeURIComponent(runtime)}${instanceId ? `?instance=${encodeURIComponent(instanceId)}` : ''}`); }
  agentCatalog() { return this.request<import('./settings/types').Catalog>('/agent-config/catalog'); }
  instanceLaunch(id: string, instanceId: string) { return this.request<CatalogLaunchView>(`${projectPath(id)}/instances/${encodeURIComponent(instanceId)}/launch`); }
  saveInstanceLaunch(id: string, instanceId: string, body: CatalogLaunchWrite) { return this.request<AgentInstance>(`${projectPath(id)}/instances/${encodeURIComponent(instanceId)}/launch`, body, 'PUT'); }
  nativeProfile(id: string, instanceId: string) { return this.request<NativeProfileState>(`${projectPath(id)}/instances/${encodeURIComponent(instanceId)}/profile`); }
  previewNativeProfile(id: string, instanceId: string, selection: NativeProfileSelection) { return this.request<NativeProfilePreview>(`${projectPath(id)}/instances/${encodeURIComponent(instanceId)}/profile/preview`, { selection }); }
  saveNativeProfile(id: string, instanceId: string, body: { command_id: string; expected_version: string; selection: NativeProfileSelection; consent: NativeConsent }) { return this.request<AgentInstance>(`${projectPath(id)}/instances/${encodeURIComponent(instanceId)}/profile`, body, 'PUT'); }
  /** RestartInstance: answers the instance's pending-restart prompt; the native session always comes from the registration. */
  restartInstance(id: string, instanceId: string, body: RestartWrite) { return this.request<ProjectSnapshot & { restart: RestartRequestView }>(`${projectPath(id)}/instances/${encodeURIComponent(instanceId)}/restart`, body); }
  // Wave 2 — C5-2 Curated Skills & ContextManifest
  listCuratedSkills(projectId: string, options?: { includeArchived?: boolean; signal?: AbortSignal }) {
    const suffix = options?.includeArchived ? '?include_archived=true' : '';
    return this.request<CuratedSkillRecord[]>(`${projectPath(projectId)}/skills/curated${suffix}`, undefined, 'GET', { signal: options?.signal });
  }
  saveCuratedSkill(projectId: string, body: CuratedSkillWriteRequest, signal?: AbortSignal) {
    return this.request<CuratedSkillRecord>(`${projectPath(projectId)}/skills/curated`, body, 'POST', { signal });
  }
  archiveCuratedSkill(projectId: string, skillId: string, body: CuratedSkillArchiveRequest, signal?: AbortSignal) {
    return this.request<CuratedSkillRecord>(`${projectPath(projectId)}/skills/curated/${encodeURIComponent(skillId)}/archive`, body, 'POST', { signal });
  }
  restoreCuratedSkill(projectId: string, skillId: string, body: CuratedSkillRestoreRequest, signal?: AbortSignal) {
    return this.request<CuratedSkillRecord>(`${projectPath(projectId)}/skills/curated/${encodeURIComponent(skillId)}/restore`, body, 'POST', { signal });
  }
  readCuratedSkillRevision(projectId: string, skillId: string, revision: number, signal?: AbortSignal) {
    return this.request<CuratedSkillRevisionContent>(`${projectPath(projectId)}/skills/curated/${encodeURIComponent(skillId)}/revisions/${encodeURIComponent(String(revision))}`, undefined, 'GET', { signal });
  }
  validateContextManifest(projectId: string, body: ContextManifestValidateRequest, signal?: AbortSignal) {
    return this.request<ContextManifestValidationResponse>(`${projectPath(projectId)}/context-manifest/validate`, body, 'POST', { signal });
  }
  // Wave 2 — C5-3 Research Curated Skills & ORX Parse
  researchCuratedSkills(options?: { category?: ResearchSkillCategory | string; q?: string; signal?: AbortSignal }) {
    const params = new URLSearchParams();
    if (options?.category !== undefined && options.category !== '') params.set('category', options.category);
    if (options?.q !== undefined && options.q !== '') params.set('q', options.q);
    const suffix = params.size ? `?${params}` : '';
    return this.request<ResearchCuratedSkillsResponse>(`/research/curated-skills${suffix}`, undefined, 'GET', { signal: options?.signal });
  }
  parseOrxLines(body: OrxParseRequest, signal?: AbortSignal) {
    return this.request<OrxParseResponse>('/research/orx/parse', body, 'POST', { signal });
  }
}
function query(after?: string | null) { return `?limit=50${after ? `&after=${encodeURIComponent(after)}` : ''}`; }

function projectPath(id: string) { return `/projects/${encodeURIComponent(id)}`; }
function materialPath(projectId: string, id?: string) { return `${projectPath(projectId)}/materials${id === undefined ? '' : `/${encodeURIComponent(id)}`}`; }
function materialPageQuery(after?: string, limit?: number) { const params = new URLSearchParams(); if (after !== undefined) params.set('after', after); if (limit !== undefined) params.set('limit', String(limit)); return params.size ? `?${params}` : ''; }

/** Adapts an `ApiClient` to the `DiagramSyncClient` interface used by `DiagramStudio` and `DiagramListPanel`. */
export function createDiagramSyncClient(api: ApiClient): DiagramSyncClient {
  return {
    feedSource: api,
    async listDiagrams(projectId: string, signal?: AbortSignal): Promise<DiagramSummary[]> {
      const listed = await api.diagrams(projectId, { signal });
      return listed.items.map(item => {
        const normalized = item.path.replace(/\\/g, '/');
        const slash = normalized.lastIndexOf('/');
        const name = slash >= 0 ? normalized.slice(slash + 1) : normalized;
        return {
          path: item.path,
          name,
          sizeBytes: item.byte_length,
          modifiedAtMs: item.modified_ms,
          etag: item.etag,
          pageCount: item.page_count,
          nodeCount: item.pages.reduce((sum, page) => sum + page.node_count, 0),
          edgeCount: item.pages.reduce((sum, page) => sum + page.edge_count, 0),
          pages: item.pages.map(page => ({
            id: page.id,
            name: page.name,
            nodeCount: page.node_count,
            edgeCount: page.edge_count,
          })),
        };
      });
    },
    async readDiagram(
      projectId: string,
      path: string,
      signal?: AbortSignal,
      ifNoneMatch?: string | null,
    ): Promise<DiagramReadResult | null> {
      const result = await api.diagramRead(projectId, path, {
        signal,
        ...(ifNoneMatch ? { ifNoneMatch } : {}),
      });
      if (result === null) return null;
      return {
        path: result.path,
        xml: result.xml,
        etag: result.etag,
        modifiedAtMs: result.modified_ms,
        byteLength: result.byte_length,
      };
    },
    async deleteDiagram(
      projectId: string,
      path: string,
      expectedEtag?: string | null,
    ): Promise<void> {
      await api.diagramDelete(projectId, path, expectedEtag);
    },
    async renameDiagram(
      projectId: string,
      path: string,
      newPath: string,
      expectedEtag?: string | null,
    ): Promise<DiagramSummary> {
      const result = await api.diagramRename(projectId, {
        path,
        new_path: newPath,
        expected_etag: expectedEtag ?? null,
      });
      const normalized = result.path.replace(/\\/g, '/');
      const slash = normalized.lastIndexOf('/');
      const name = slash >= 0 ? normalized.slice(slash + 1) : normalized;
      return {
        path: result.path,
        name,
        etag: result.etag,
        sizeBytes: result.byte_length,
        modifiedAtMs: result.modified_ms,
      };
    },
    async writeDiagram(
      projectId: string,
      path: string,
      xml: string,
      options?: { expectedEtag?: string; force?: boolean; mustNotExist?: boolean; must_not_exist?: boolean; signal?: AbortSignal },
    ): Promise<DiagramWriteResult> {
      const mustNotExist = Boolean(options?.mustNotExist ?? options?.must_not_exist);
      const result = await api.diagramWrite(
        projectId,
        {
          path,
          xml,
          expected_etag: options?.force ? null : (options?.expectedEtag ?? null),
          create_if_missing: true,
          ...(mustNotExist ? { must_not_exist: true } : {}),
        },
        options?.signal,
      );
      return {
        path: result.path,
        etag: result.etag,
        modifiedAtMs: result.modified_ms,
        byteLength: result.byte_length,
      };
    },
    async createDiagram(projectId: string, path: string, xml: string, signal?: AbortSignal): Promise<DiagramWriteResult> {
      const result = await api.diagramWrite(
        projectId,
        { path, xml, create_if_missing: true, must_not_exist: true },
        signal,
      );
      return {
        path: result.path,
        etag: result.etag,
        modifiedAtMs: result.modified_ms,
        byteLength: result.byte_length,
      };
    },
    async registerAsMaterial(
      projectId: string,
      path: string,
      options?: { title?: string; summary?: string },
    ): Promise<{ materialId?: string; message?: string }> {
      const normalized = path.replace(/\\/g, '/');
      const baseName = normalized.slice(normalized.lastIndexOf('/') + 1) || normalized;
      const title = (options?.title?.trim() || baseName.replace(/\.drawio(?:\.xml)?$/i, '') || baseName).slice(0, 200);
      const created = await api.createMaterial(projectId, {
        command_id: newId('material'),
        material_id: newId('mat'),
        title,
        category: '结果',
        tags: ['diagram', 'drawio'],
        content: { kind: 'workspace_file', path },
        change_note: options?.summary?.trim() || `登记图表文件 ${path}`,
        origin: null,
        inputs: [],
      });
      return {
        materialId: created.material_id,
        message: '已将此图表登记为项目资料',
      };
    },
  };
}

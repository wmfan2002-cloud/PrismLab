// DTOs of /api/v1/agent-config (docs/architecture/WEB_CONTRACTS.md, "用户级 Agent 渠道与连通检查"). Versions are
// decimal strings. Saved keys and header values are returned only as key_mask/header_masks.

export type ConfigRuntime = 'claude' | 'codex' | 'opencode' | 'pi' | 'kimi' | 'qwen' | 'codebuddy' | 'copilot' | 'droid' | 'grok-build' | 'dsh';
export type ApiProtocol = 'anthropic-messages' | 'openai-responses' | 'openai-chat';
export type ApiAuth = 'x-api-key' | 'bearer' | 'none';
export type ModelOrigin = 'manual' | 'preset' | 'remote';

export type ChannelModel = {
  id: string;
  label: string | null;
  origin: ModelOrigin;
  observed_at: string | null;
  reasoning?: boolean;
  reasoning_efforts?: string[];
  default_effort?: string | null;
  service_tiers?: string[];
  fast_mode?: boolean;
  context_window?: number;
  max_output_tokens?: number;
  custom_efforts?: string[];
  reasoning_disabled?: boolean;
  fast_offered?: boolean;
};
export type ChannelView = {
  id: string; version: string; name: string; preset_id: string | null; provider_label: string;
  protocol: ApiProtocol; base_url: string; auth: ApiAuth; key_mask: string | null; models: ChannelModel[]; default_model: string | null;
  header_masks?: Record<string, string>;
  /** Credential-free HTTP(S) CONNECT origin used only by Lab's channel checks. */
  http_proxy?: string | null;
};
/** Write-only key operation. `set` is the only shape that ever carries a key, and only in a request body. */
export type SecretUpdate = { op: 'keep' } | { op: 'set'; value: string } | { op: 'clear' };
export type HttpProxyUpdate = { op: 'keep' } | { op: 'set'; url: string } | { op: 'clear' };
export type ChannelWrite = {
  command_id: string; expected_version: string; name: string; preset_id: string | null; provider_label: string;
  protocol: ApiProtocol; base_url: string; auth: ApiAuth; key: SecretUpdate; models: ChannelModel[]; default_model: string | null;
  allow_loopback_http: boolean;
  /** Per-header patches; omission keeps saved values. Responses expose only header_masks. */
  headers?: Record<string, SecretUpdate>;
  /** Omission keeps the saved check proxy; clear selects direct checks. */
  http_proxy?: HttpProxyUpdate;
};
export type ChannelWriteReceipt = { command_id: string; channel: ChannelView };
export type AuthObserved = 'present' | 'absent' | 'unknown';
export type NativeChannelDraft = {
  source_id: string; name: string; provider_label: string; protocol: ApiProtocol; base_url: string; suggested_auth: ApiAuth;
  models: ChannelModel[]; default_model: string | null;
  auth_observed?: AuthObserved;
  key_mask?: string | null;
};
export type NativeChannelDrafts = { runtime: string; target_path: string; additional_paths: string[]; drafts: NativeChannelDraft[]; notices: string[] };
export type AgentModelsView = {
  runtime: string;
  display_name: string;
  config_writer: ConfigRuntime | 'none';
  default_model: string | null;
  default_thinking: string | null;
  notices: string[];
  controls?: import('../chat/nativeModels').NativeModelControls | null;
  items: import('../chat/nativeModels').NativeModelChoice[];
};
export type AntigravityAuthMode = 'auto' | 'google_account' | 'local_api_key';
export type RuntimeAuthLocalConfig = {
  source: 'magpie' | 'environment' | 'none';
  model: string | null;
  models: number;
  endpoint: string | null;
  endpoint_reason: 'environment' | 'resolved_at_launch' | 'none';
  key_mask: string | null;
};
export type RuntimeAuthView = {
  runtime: string;
  version: string;
  mode: AntigravityAuthMode;
  resolved: 'google_account' | 'local_api_key';
  resolution: 'explicit' | 'local_config_present' | 'native_login';
  local_config: RuntimeAuthLocalConfig;
  hot_reload: 'requires_restart';
};
export type RuntimeAuthReceipt = RuntimeAuthView & { command_id: string };
export type AgentInstallMethod = 'self' | 'npm' | 'bun' | 'pnpm' | 'brew' | 'unknown';
export type AgentUpdateInfo = {
  agent_id: string;
  installed_version: string | null;
  latest_version: string | null;
  update_available: boolean;
  install_method: AgentInstallMethod;
  update_command: string | null;
  checked_at: string | null;
};
export type AgentUpdatesView = {
  items: AgentUpdateInfo[];
  checked_at: string | null;
};
export type AntigravityOAuthPhase = 'idle' | 'starting' | 'waiting_for_code' | 'verifying' | 'succeeded' | 'failed' | 'cancelled';
export type AntigravityOAuthView = {
  flow_id: string | null;
  phase: AntigravityOAuthPhase;
  authorization_url: string | null;
  error_code: string | null;
  message: string | null;
};
export type DeleteChannelReceipt = { command_id: string; channel_id: string; deleted_version: string };
export type Preset = { id: string; name: string; protocol: ApiProtocol; base_url: string; auth: ApiAuth };

export type AppliedStatus = 'unmanaged' | 'managed' | 'restored' | 'released';
export type AppliedView = {
  runtime: ConfigRuntime; version: string; target_path: string; status: AppliedStatus;
  channel_id: string | null; channel_version: string | null; pending_write: boolean;
  /** After a release only: the channel Lab last wrote. A historical fact, not proof that the file still matches it. */
  released_channel_id: string | null;
  current?: { state: 'absent' | 'read' | 'unreadable'; model: string | null; provider: string | null; base_host: string | null };
};
export type NativeAction = { action: 'apply'; channel_id: string; channel_version: string; model?: string } | { action: 'restore' | 'rollback' };
export type FieldDisplay = { kind: 'absent' } | { kind: 'masked' } | { kind: 'value'; value: unknown };
export type FieldDiff = { path: string; change: 'add' | 'change' | 'remove'; before: FieldDisplay; after: FieldDisplay };
export type NativePreview = {
  preview_id: string; runtime: ConfigRuntime; target_path: string; expected_version: string; action: NativeAction;
  additional_paths?: string[];
  changes: FieldDiff[]; warnings: string[]; valid_for_seconds: number;
};
export type NativeTarget = { provider: string | null; model: string | null; base_host: string | null; requires_native_resolution: boolean };
export type NativeConfigChanged = { runtime: ConfigRuntime; target_path: string; applied_version: string; changed_fields: string[]; target: NativeTarget };
/** How a write that changed native fields reaches the instances of every open Project. Names only: no paths or values. */
export type RestartEffect = 'restart_required' | 'hot_reload' | 'next_start';
export type RestartProject = { project_id: string; project_name: string; conversation_id?: string; conversation_name?: string };
export type RestartInstance = RestartProject & { instance_id: string; instance_label: string; effect?: RestartEffect };
export type RestartSummary = { affected: RestartInstance[]; unaffected: RestartInstance[]; unavailable_projects: RestartProject[]; terminal_hint: string };
export type NativeWriteReceipt = {
  command_id: string; runtime: ConfigRuntime; applied_version: string; status: AppliedStatus; backup_id: string | null; change: NativeConfigChanged | null;
  /** Only on an apply/restore response: `null` when no field changed. A receipt read back via `/operations` has none. */
  restart?: RestartSummary | null;
};
export type ConfirmWrite = { command_id: string; expected_version: string; preview_id: string; confirm_native_write: true };
export type ReleaseWrite = { command_id: string; expected_version: string; confirm_release: true };

// Catalog (crates/prismlab-host/src/agent_config/catalog.rs). Only the fields this page reads are typed.
export type CatalogPlatform = 'any' | 'windows' | 'macos' | 'linux';
export type NativeLoginTerminalScope = { project_id?: string | null; conversation_id?: string | null; instance_id?: string | null };
export type NativeLoginTerminalPreview = {
  runtime: string; platform: Exclude<CatalogPlatform, 'any'>; supported: boolean; code: string | null; detail: string | null;
  scope: NativeLoginTerminalScope; source_kind: 'direct_local' | 'copy_local' | 'private_login' | 'environment_only' | 'unknown';
  instance_version: string | null; installed_version: string | null; command: string | null; executable: string | null;
  arguments: string[]; working_directory: string; configuration_sources: { label: string; path: string }[];
  instruction: string | null; source_url: string | null; checked_at: string | null;
};
export type NativeLoginTerminalReceipt = { opened: true; runtime: string; message: string };
export type InstallShell = 'powershell' | 'cmd' | 'posix_sh';
export type InstallGuide = {
  platform: CatalogPlatform; shell: InstallShell; method: string; command: string | null; prerequisites: string[];
  administrator: 'required' | 'not_required' | 'unknown'; executes_remote_script: boolean; source_url: string; checked_at: string;
  status: 'verified' | 'unverified';
  source_kind?: 'vendor' | 'community';
};
export type CatalogEvidence = { kind: string; version: string | null; date: string; ref: string };
export type Capability = import('../capabilities').CapabilityClaim & { evidence: CatalogEvidence[] };
export type AgentEntry = {
  id: string; display_name: string; executable_names: string[]; install_guides: InstallGuide[];
  login_guides?: { platform: CatalogPlatform; shell: string; command: string | null; instruction: string; source_url: string; checked_at: string; status: 'verified' | 'unverified' }[];
  notices?: { code: string; message: string }[]; config_writer: ConfigRuntime | 'none';
  integration_status: 'integrated' | 'experimental' | 'driver_pending' | 'not_integrated'; automatic_only: boolean;
  capabilities: Record<string, Capability>; config_paths: { platform: CatalogPlatform; alternatives: string[] }[];
};
export type CatalogDiagnostic = { file_name: string; code: string };
export type Catalog = { schema_version: number; agents: AgentEntry[]; diagnostics: CatalogDiagnostic[] };

export type OperationState = 'sending' | 'succeeded' | 'failed' | 'outcome_unknown';
export type DiscoveredExecutable = { discovered_path: string; executable: string; node_executable: string | null; package_name: string | null; package_version: string | null };
export type VersionProbe = { executable: string; version?: string | null; code?: string };
export type DiscoveryItem = {
  agent_id: string; status: 'executable_found' | 'traces_only' | 'not_found' | 'unknown';
  executables: DiscoveredExecutable[]; traces: string[]; diagnostics: string[]; versions: VersionProbe[];
};
export type ScanView = { operation_id: string; command_id: string; probe_versions: boolean; state: OperationState; result: { items: DiscoveryItem[] } | null };
export type Detections = ScanView | { state: 'not_scanned'; items: [] };

export type CheckKind = 'local_conditions' | 'models' | 'minimal_request';
export type CheckSource = 'direct_local' | 'copy_local' | 'private_login' | 'environment_only';
export type CheckRequest = { channel_id: string; channel_version: string; kind: CheckKind; runtime: ConfigRuntime | null; source: CheckSource | null; model: string | null };
export type CheckConnectionRoute = { kind: 'direct' } | { kind: 'http_proxy'; origin: string };
export type CheckPreview = {
  preview_id: string; request: CheckRequest; protocol: ApiProtocol; base_host: string; target_origin: string; target_path: string;
  requires_network: boolean; possible_charge: boolean; valid_for_seconds: number;
  connection_route?: CheckConnectionRoute | null;
};
export type LocalCondition = { code: string; status: 'passed' | 'blocked' | 'unknown' };
export type CheckView = {
  check_id: string; command_id: string; request: CheckRequest; protocol: ApiProtocol; base_host: string; model: string | null;
  state: OperationState; code: string | null; elapsed_ms: number; models: ChannelModel[]; local_conditions: LocalCondition[];
  connection_route?: CheckConnectionRoute | null;
};
export type CheckWrite = {
  command_id: string; expected_version: string; request: CheckRequest; preview_id: string | null; confirm_network: boolean; confirm_possible_charge: boolean;
};

/** `/operations/{command_id}`: the masked receipt of any command, including a native write still pending. */
export type Operation =
  | { kind: 'channel_write'; receipt: ChannelWriteReceipt }
  | { kind: 'channel_delete'; receipt: DeleteChannelReceipt }
  | { kind: 'runtime_auth'; receipt: RuntimeAuthReceipt }
  | { kind: 'native_write'; receipt: NativeWriteReceipt }
  | { kind: 'native_pending'; receipt: { command_id: string; runtime: ConfigRuntime; applied_version: string } }
  | { kind: 'native_aborted'; receipt: { command_id: string } }
  | { kind: 'check'; receipt: CheckView }
  | { kind: 'scan'; receipt: ScanView };
export type StorageLocation = { kind: 'catalog' | 'agent_config' | 'workspace' | 'project_state'; path: string; project_id: string | null; project_name: string | null; status: 'available' | 'missing' | 'unreadable' };
export type StorageLocations = { items: StorageLocation[]; truncated: boolean };
export type StorageOpenWrite = { kind: StorageLocation['kind']; project_id?: string };
export type StorageOpenResult = { opened: true; message: string };

export type TeamMemberPreference = {
  enabled: boolean;
  default_model?: string | null;
  role_description?: string | null;
};
export type TeamPreferences = {
  mode: 'all_installed' | 'selected';
  members: Record<string, TeamMemberPreference>;
};

export type AgentUpdateRunResult = {
  agent_id: string;
  ok: boolean;
  exit_code: number | null;
  command: string;
  output: string;
  installed_version: string | null;
  latest_version: string | null;
  update_available: boolean;
  error: string | null;
};

export type ExecutablePickerState = 'pending' | 'selected' | 'cancelled' | 'failed';
export type ExecutablePickerResult = {
  request_id: string;
  state: ExecutablePickerState;
  path: string | null;
  message: string | null;
};

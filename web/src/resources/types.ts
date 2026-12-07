export const RESOURCE_SECRET_MASK = '••••••••';
export type ResourceKind = 'prompt' | 'mcp' | 'skill';
export type SecretUpdate = { op: 'keep' } | { op: 'set'; value: string } | { op: 'clear' };
export type ArgumentsUpdate = { op: 'keep' } | { op: 'set'; value: string[] } | { op: 'clear' };
export type PromptDefinition = { kind: 'prompt'; name: string; description: string; body: string };
export type SkillDefinition = { kind: 'skill'; name: string; description: string; files: { path: string; byte_length: number }[]; native_format_verified: boolean };
export type SkillBundle = { files: { path: string; text: string }[] };
export type McpDefinition = {
  kind: 'mcp'; name: string; description: string; transport: 'stdio' | 'http';
  command: string | null; url: string | null; args: string[];
  env: Record<string, string>; headers: Record<string, string>;
  allow_private_network?: boolean;
};
/** MCP argument/environment/header values are masks, never saved secrets. */
export type ResourceView = { resource_id: string; version: string; updated_at_ms: number; definition: PromptDefinition | McpDefinition | SkillDefinition; skill_import?: SkillImportReview | null; oauth_enabled?: boolean; oauth_owned?: boolean };
export type ResourceInput = PromptDefinition | { kind: 'skill'; name: string; description: string; bundle: SkillBundle } | (Omit<McpDefinition, 'args' | 'env' | 'headers'> & {
  args: ArgumentsUpdate; env: Record<string, SecretUpdate>; headers: Record<string, SecretUpdate>;
});
export type ResourceWrite = { command_id: string; expected_version: string; definition: ResourceInput };
export type ResourceDelete = { command_id: string; expected_version: string };
export type ResourceReceipt = { command_id: string; resource: { resource_id: string; version: string; name: string; kind: ResourceKind } | null; deleted_id: string | null };
export type ResourceReference = {
  source: 'library' | 'native_observation'; kind: 'mcp' | 'skill'; name: string;
  resource_id?: string; version?: string; project_id?: string; conversation_id?: string;
  task_id?: string; run_id?: string; attempt_id?: string; runtime?: string;
};
/** Prompts insert editable text; tool selections attach a proposal with its exact source. */
export type ResourceSelection = { id: string; title: string } & (
  | { kind: 'prompt'; text: string; reference?: never }
  | { kind: 'mcp' | 'skill'; reference: ResourceReference; text?: never }
);
export type ResourceSelectionResult = { error: string } | void;
export type ObservedResource = {
  id: string; kind: 'mcp' | 'skill'; name: string; description: string;
  runtime: string; runtimeVersion: string; taskTitle: string; taskId: string; runId: string; attemptId: string;
  observedAt: number | null; state: 'starting' | 'ready' | 'failed' | 'cancelled' | 'listed';
  configured: 'inherited' | 'inherited_plus_pinned' | 'disabled' | 'unknown'; scope: string | null; partial: boolean;
};
export type NativeResourceReport = { items: ObservedResource[]; notices: string[]; taskCount: number };
export type LocalResourceSource = { agent_id: string; label: string; path: string };
export type LocalResource = {
  local_id: string; kind: 'mcp' | 'skill'; name: string; description: string;
  sources: LocalResourceSource[]; state: 'configured' | 'disabled' | 'discovered';
  transport: 'stdio' | 'http' | null; importable: boolean; import_note: string | null;
};
export type LocalResourceInventory = { items: LocalResource[]; notices: { source: string; code: string }[]; checked_sources: LocalResourceSource[] };
export type LocalResourcePreview = { preview_id: string; local_id: string; resource_id: string; definition: McpDefinition | SkillDefinition; sources: LocalResourceSource[]; skill_import?: SkillImportReview | null; skill_files?: SkillBundle['files'] | null };
export type LocalResourceImport = { command_id: string; preview_id: string; resource_id: string; confirmed: boolean };
/** A Skill shipped with PrismLab; `offered` is whether Agents may load it on demand. */
export type BuiltinSkill = {
  id: string; pack: string; folder: string; name: string; title: string; summary: string; description: string; category: string;
  license: string; copyright: string; source: string; files: { path: string; byte_length: number }[]; offered: boolean;
};
/** A template of a well-known MCP server. It runs nothing until saved to the library and allowed. */
export type BuiltinMcp = {
  id: string; name: string; description: string; category: string; transport: 'stdio' | 'http';
  command: string | null; args: string[]; url: string | null; env: { name: string; required: boolean; description: string }[];
  headers: { name: string; required: boolean; description: string }[];
  requires: string | null; homepage: string; license: string | null; data_flow: string | null;
  saved_resource_id: string | null; allowed: boolean;
};
/** The user's on-demand choices: saved MCP definitions Agents may call, and Skills that are not offered. */
export type ResourceRouting = {
  mcp_allowed: string[];
  skills_off: string[];
  native_mcp_on_demand?: boolean;
  skills_auto_routing?: boolean;
};
export type ResourceStatusFilter = 'all' | 'enabled' | 'disabled';
/** Complete offered catalog; reading it never starts an MCP server or loads a Skill body. */
export type OnDemandResource = {
  id: string; kind: 'skill' | 'mcp'; name: string; description: string;
  category?: string | null; source: string; version?: string | null;
  metadata?: {
    task_types: string[]; triggers: string[]; deliverables: string[];
    exclusions: string[]; dependencies: string[]; automatic: boolean;
    method_group?: string; language?: 'zh' | 'en'; data_flow?: string; requires?: string;
  };
};
/** One start of a saved MCP server at the user's request: the tools it offers, or why it could not be used. */
export type McpCheck = { ok: true; tools: { name: string; description: string }[] } | { ok: false; starting: boolean; reason: string };
export type BuiltinCatalog = { skills: BuiltinSkill[]; mcp: BuiltinMcp[]; routing: ResourceRouting };

export type SkillFinding = { path: string; line: number; severity: string; code: string; reason: string };
export type RemoteSkillOrigin = { repository: string; requested_ref: string; commit: string; directory: string };
export type SkillImportReview = { findings: SkillFinding[]; held: boolean; origin?: RemoteSkillOrigin | null };
export type SkillReview = { findings: SkillFinding[]; held_on_import: boolean };
export type RemoteSkillRequest = { repository: string; revision: string; directory: string; resource_id: string; name: string; description: string };
export type RemoteSkillPreview = {
  preview_id: string; resource_id: string; name: string; description: string; origin: RemoteSkillOrigin;
  files: { path: string; byte_length: number | null; limitation: string | null; text: string | null }[];
  complete: boolean; importable: boolean; notices: string[]; findings: SkillFinding[]; held_on_import: boolean;
};
export type RemoteSkillImport = { command_id: string; preview_id: string; resource_id: string; confirmed: boolean };
export type OAuthPreview = {
  preview_id: string; resource_id: string; name: string; resource: string; authorization_servers: string[];
  issuer: string; authorization_endpoint: string; token_endpoint: string; registration_available: boolean; scopes_supported: string[];
};
export type OAuthStart = { command_id: string; preview_id: string; client_id?: string; scopes: string[]; callback_port?: number; confirmed: boolean };
export type OAuthStatus = {
  resource_id: string; state: string; generation: string | null; command_id: string | null; issuer: string | null; scopes: string[]; scopes_reported: boolean;
  expires_at_ms: number | null; refresh_available: boolean; authorization_url: string | null; redirect_uri: string | null; reason: string | null;
};

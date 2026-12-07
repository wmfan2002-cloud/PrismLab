import { ApiError } from '../api';
import { resolveApiUrl } from '../runtimeConnection';
import type { ApiAuth, ApiProtocol, AuthObserved, ChannelModel, ChannelView } from './types';

export type MagpieProviderSummary = {
  name: string;
  protocol: ApiProtocol | null;
  base_url: string | null;
  model_count: number;
};

export type MagpieDetectionView = {
  detected: boolean;
  running?: boolean;
  executable_path: string | null;
  version: string | null;
  config_path: string | null;
  config_dir?: string | null;
  gateway_url?: string | null;
  anthropic_base_url?: string | null;
  openai_base_url?: string | null;
  models?: ChannelModel[];
  existing_channel_ids?: string[];
  existing_protocols?: ApiProtocol[];
  caller_key_configured?: boolean;
  gateway_auth_hint?: string | null;
  detail?: string;
  providers: MagpieProviderSummary[];
  notices: string[];
};

export type MagpieImportInput = {
  command_id: string;
  protocol: ApiProtocol;
  name?: string;
  api_key?: string;
  base_url?: string;
};

export type MagpieImportResult = {
  imported: boolean;
  created?: boolean;
  channel?: ChannelView;
  channel_id: string | null;
  channel_name: string;
  protocol: ApiProtocol;
  model_count: number;
  notices: string[];
};

export type ProviderActiveSource = 'native_account' | 'magpie' | 'channel' | 'custom_api';

export type ProviderAccountView = {
  id: string;
  provider: string;
  provider_id?: string;
  display_name: string;
  provider_label?: string;
  runtimes?: string[];
  kind: 'oauth' | 'api_key' | 'local' | 'unknown';
  auth_kind?: 'native_cli' | 'oauth_browser';
  status: 'connected' | 'not_configured' | 'expired' | 'unknown';
  native_status?: 'signed_in' | 'signed_out' | 'unknown' | 'overridden_by_channel';
  active_source?: ProviderActiveSource;
  active_channel_id?: string | null;
  active_channel_name?: string | null;
  active_base_url?: string | null;
  active_model?: string | null;
  can_use_api_channel?: boolean;
  login_command?: string | null;
  detail?: string;
  protocol: ApiProtocol | null;
  last_checked_at: string | null;
  notices: string[];
};

export type AgentModelSourceView = {
  runtime: string;
  source: 'magpie' | 'channel' | 'custom_api' | 'native' | 'none';
  mode?: 'provider_account' | 'api_channel';
  provider_account_id?: string | null;
  channel_id: string | null;
  channel_name: string | null;
  provider_label: string | null;
  protocol: ApiProtocol | null;
  base_url: string | null;
  default_model: string | null;
  active_model?: string | null;
  can_use_api_channel?: boolean;
  can_use_provider_account?: boolean;
  detail?: string;
  models: ChannelModel[];
  notices: string[];
};

export type NativeChannelDraftItem = {
  source_id: string;
  runtime?: string;
  name: string;
  provider_label: string;
  protocol: ApiProtocol;
  base_url: string;
  suggested_auth: ApiAuth;
  models: ChannelModel[];
  default_model: string | null;
  auth_observed?: AuthObserved;
  key_mask?: string | null;
};

export type NativeChannelDraftsResponse = { items: NativeChannelDraftItem[]; notices: string[] };

export type ProviderAccountsResponse = { items: ProviderAccountView[] };

const BASE_PATH = '/api/v1/agent-config';

/** Client of the local Magpie detection/import and provider account projections. */
export class MagpieAndAccountsApi {
  constructor(
    private readonly token: string,
    private readonly transport: typeof fetch = (input, init) => globalThis.fetch(input, init),
    private readonly apiOrigin?: string,
  ) {}

  private async request<T>(path: string, body: unknown, method: string, signal?: AbortSignal): Promise<T> {
    let response: Response;
    try {
      response = await this.transport(resolveApiUrl(path, this.apiOrigin), {
        method,
        headers: { Authorization: `Bearer ${this.token}`, ...(body === undefined ? {} : { 'Content-Type': 'application/json' }) },
        cache: 'no-store',
        credentials: 'omit',
        signal: signal ?? null,
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      });
    } catch {
      throw new ApiError('network_error', '无法连接本地服务。请检查启动终端是否仍在运行。');
    }
    if (response.status === 413) {
      throw new ApiError('payload_too_large', '请求内容过大，请精简模型数量或配置项后重试。', 413);
    }
    let payload: unknown;
    try { payload = await response.json(); }
    catch { throw new ApiError('invalid_response', '本地服务返回了无法读取的响应，请刷新后核对。', response.ok ? 0 : response.status); }
    if (!response.ok) {
      const error = (payload as { error?: { code?: unknown; message?: unknown } } | null)?.error;
      throw new ApiError(text(error?.code) ?? 'request_failed', text(error?.message) ?? '请求未成功，请刷新状态后重试。', response.status);
    }
    return payload as T;
  }

  async detectMagpie(signal?: AbortSignal): Promise<MagpieDetectionView> {
    const raw = await this.request<Record<string, unknown>>(`${BASE_PATH}/magpie/detect`, undefined, 'GET', signal);
    return decodeMagpieDetection(raw);
  }

  async importMagpie(input: MagpieImportInput): Promise<MagpieImportResult> {
    const body: Record<string, string> = {
      command_id: input.command_id,
      protocol: input.protocol,
    };
    const trimmedName = input.name?.trim();
    if (trimmedName) body.name = trimmedName;
    const trimmedKey = input.api_key?.trim();
    if (trimmedKey) body.api_key = trimmedKey;
    const trimmedBaseUrl = input.base_url?.trim();
    if (trimmedBaseUrl) body.base_url = trimmedBaseUrl;
    const raw = await this.request<Record<string, unknown>>(`${BASE_PATH}/magpie/import`, body, 'POST');
    return decodeMagpieImport(raw, input.protocol);
  }

  async nativeDrafts(signal?: AbortSignal): Promise<NativeChannelDraftsResponse> {
    const raw = await this.request<Record<string, unknown>>(`${BASE_PATH}/native-drafts`, undefined, 'GET', signal);
    return decodeNativeDrafts(raw);
  }

  async providerAccounts(signal?: AbortSignal): Promise<ProviderAccountsResponse> {
    const raw = await this.request<Record<string, unknown>>(`${BASE_PATH}/provider-accounts`, undefined, 'GET', signal);
    const items = Array.isArray(raw?.items) ? raw.items.map(decodeProviderAccount) : [];
    return { items };
  }

  async agentModelSource(runtime: string, signal?: AbortSignal): Promise<AgentModelSourceView> {
    const raw = await this.request<Record<string, unknown>>(`${BASE_PATH}/agents/${segment(runtime)}/model-source`, undefined, 'GET', signal);
    return decodeAgentModelSource(raw, runtime);
  }
}

export function decodeMagpieDetection(raw: Record<string, unknown>): MagpieDetectionView {
  const detected = raw.detected === true;
  const running = typeof raw.running === 'boolean' ? raw.running : undefined;
  const configDir = text(raw.config_dir) ?? text(raw.config_path) ?? null;
  const gatewayUrl = text(raw.gateway_url) ?? null;
  const anthropicBase = text(raw.anthropic_base_url) ?? gatewayUrl;
  const openaiBase = text(raw.openai_base_url) ?? (gatewayUrl ? `${gatewayUrl.replace(/\/+$/, '')}/v1` : null);
  const models = Array.isArray(raw.models) ? (raw.models as ChannelModel[]) : [];
  const detail = text(raw.detail);
  const notices = stringList(raw.notices);
  const existingProtocols = Array.isArray(raw.existing_protocols)
    ? raw.existing_protocols.map(normalizeProtocol).filter((item): item is ApiProtocol => item !== null)
    : undefined;
  const callerKeyConfigured = typeof raw.caller_key_configured === 'boolean' ? raw.caller_key_configured : undefined;
  const gatewayAuthHint = text(raw.gateway_auth_hint) ?? null;

  let providers: MagpieProviderSummary[];
  if (Array.isArray(raw.providers)) {
    providers = raw.providers as MagpieProviderSummary[];
  } else if (running) {
    providers = [
      {
        name: '本机 Magpie 网关',
        protocol: 'anthropic-messages',
        base_url: gatewayUrl,
        model_count: models.length,
      },
    ];
  } else {
    providers = [];
  }

  return {
    detected,
    ...(running !== undefined ? { running } : {}),
    executable_path: text(raw.executable_path) ?? null,
    version: text(raw.version) ?? null,
    config_path: configDir,
    config_dir: configDir,
    gateway_url: gatewayUrl,
    anthropic_base_url: anthropicBase,
    openai_base_url: openaiBase,
    models,
    existing_channel_ids: stringList(raw.existing_channel_ids),
    ...(existingProtocols !== undefined ? { existing_protocols: existingProtocols } : {}),
    ...(callerKeyConfigured !== undefined ? { caller_key_configured: callerKeyConfigured } : {}),
    gateway_auth_hint: gatewayAuthHint,
    ...(detail ? { detail } : {}),
    providers,
    notices,
  };
}

export function decodeMagpieImport(raw: Record<string, unknown>, fallbackProtocol: ApiProtocol): MagpieImportResult {
  const channel = isRecord(raw.channel) ? (raw.channel as unknown as ChannelView) : undefined;
  if (channel) {
    const created = raw.created === true;
    return {
      imported: created,
      created,
      channel,
      channel_id: text(channel.id) ?? null,
      channel_name: text(channel.name) ?? '本机 Magpie',
      protocol: normalizeProtocol(channel.protocol) ?? fallbackProtocol,
      model_count: Array.isArray(channel.models) ? channel.models.length : 0,
      notices: stringList(raw.notices),
    };
  }
  return {
    imported: raw.imported === true || raw.created === true,
    created: typeof raw.created === 'boolean' ? raw.created : raw.imported === true,
    channel_id: text(raw.channel_id) ?? null,
    channel_name: text(raw.channel_name) ?? '本机 Magpie',
    protocol: normalizeProtocol(raw.protocol) ?? fallbackProtocol,
    model_count: typeof raw.model_count === 'number' ? raw.model_count : 0,
    notices: stringList(raw.notices),
  };
}

export function decodeNativeDrafts(raw: Record<string, unknown>): NativeChannelDraftsResponse {
  const notices = stringList(raw.notices);
  const out: NativeChannelDraftItem[] = [];
  const rawItems = Array.isArray(raw.items) ? raw.items : [];
  for (const entry of rawItems) {
    if (!isRecord(entry)) continue;
    // Codex #4 returns NativeChannelDrafts[] where each entry wraps `{ runtime, drafts: NativeChannelDraft[], notices }`.
    if (Array.isArray(entry.drafts)) {
      const runtime = text(entry.runtime);
      for (const draft of entry.drafts) {
        if (!isRecord(draft)) continue;
        out.push(normalizeDraft(draft, runtime));
      }
      for (const notice of stringList(entry.notices)) {
        if (notice !== 'native_configuration_absent' && !notices.includes(notice)) {
          notices.push(notice);
        }
      }
    } else if (typeof entry.base_url === 'string') {
      out.push(normalizeDraft(entry, text(entry.runtime)));
    }
  }
  return { items: out, notices };
}

function normalizeDraft(draft: Record<string, unknown>, runtime?: string): NativeChannelDraftItem {
  return {
    source_id: text(draft.source_id) ?? `${runtime ?? 'native'}-draft`,
    ...(runtime ? { runtime } : {}),
    name: text(draft.name) ?? text(draft.provider_label) ?? '本机配置',
    provider_label: text(draft.provider_label) ?? runtime ?? '本机配置',
    protocol: normalizeProtocol(draft.protocol) ?? 'openai-chat',
    base_url: text(draft.base_url) ?? '',
    suggested_auth: normalizeAuth(draft.suggested_auth),
    models: Array.isArray(draft.models) ? (draft.models as ChannelModel[]) : [],
    default_model: text(draft.default_model) ?? null,
    auth_observed: normalizeObserved(draft.auth_observed),
    key_mask: text(draft.key_mask) ?? null,
  };
}

export function decodeProviderAccount(raw: unknown): ProviderAccountView {
  const obj = isRecord(raw) ? raw : {};
  const nativeStatus = normalizeNativeAccountStatus(obj.status);
  const mappedStatus: ProviderAccountView['status'] =
    obj.status === 'connected' || obj.status === 'signed_in'
      ? 'connected'
      : obj.status === 'expired'
        ? 'expired'
        : obj.status === 'not_configured' || obj.status === 'signed_out'
          ? 'not_configured'
          : 'unknown';
  const authKind = obj.auth_kind === 'oauth_browser' ? 'oauth_browser' : obj.auth_kind === 'native_cli' ? 'native_cli' : undefined;
  const kind: ProviderAccountView['kind'] =
    obj.kind === 'oauth' || obj.kind === 'api_key' || obj.kind === 'local'
      ? obj.kind
      : authKind === 'oauth_browser'
        ? 'oauth'
        : authKind === 'native_cli'
          ? 'local'
          : 'unknown';
  const providerId = text(obj.provider_id) ?? text(obj.provider) ?? 'unknown';
  const displayName = text(obj.provider_label) ?? text(obj.display_name) ?? providerId;
  const detail = text(obj.detail);
  const notices = stringList(obj.notices);
  if (detail && !notices.includes(detail)) notices.push(detail);

  const activeSource = normalizeProviderActiveSource(obj.active_source);
  return {
    id: text(obj.id) ?? providerId,
    provider: providerId,
    provider_id: providerId,
    display_name: displayName,
    provider_label: displayName,
    runtimes: stringList(obj.runtimes),
    kind,
    ...(authKind ? { auth_kind: authKind } : {}),
    status: mappedStatus,
    ...(nativeStatus ? { native_status: nativeStatus } : {}),
    ...(activeSource ? { active_source: activeSource } : {}),
    active_channel_id: text(obj.active_channel_id) ?? null,
    active_channel_name: text(obj.active_channel_name) ?? null,
    active_base_url: text(obj.active_base_url) ?? null,
    active_model: text(obj.active_model) ?? null,
    ...(typeof obj.can_use_api_channel === 'boolean' ? { can_use_api_channel: obj.can_use_api_channel } : {}),
    login_command: text(obj.login_command) ?? null,
    ...(detail ? { detail } : {}),
    protocol: normalizeProtocol(obj.protocol),
    last_checked_at: text(obj.last_checked_at) ?? null,
    notices,
  };
}

export function decodeAgentModelSource(raw: Record<string, unknown>, fallbackRuntime: string): AgentModelSourceView {
  const mode = raw.mode === 'api_channel' || raw.mode === 'provider_account' ? raw.mode : undefined;
  const channelName = text(raw.channel_name) ?? null;
  let source: AgentModelSourceView['source'];
  if (
    raw.source === 'magpie'
    || raw.source === 'channel'
    || raw.source === 'custom_api'
    || raw.source === 'native'
    || raw.source === 'none'
  ) {
    source = raw.source;
  } else if (mode === 'api_channel') {
    if (channelName && /magpie/i.test(channelName)) {
      source = 'magpie';
    } else if (text(raw.channel_id)) {
      source = 'channel';
    } else {
      source = 'custom_api';
    }
  } else if (mode === 'provider_account') {
    source = 'native';
  } else {
    source = 'none';
  }
  const activeModel = text(raw.active_model) ?? text(raw.default_model) ?? null;
  const detail = text(raw.detail);
  const notices = stringList(raw.notices);
  if (detail && !notices.includes(detail)) notices.push(detail);
  return {
    runtime: text(raw.runtime) ?? fallbackRuntime,
    source,
    ...(mode ? { mode } : {}),
    provider_account_id: text(raw.provider_account_id) ?? null,
    channel_id: text(raw.channel_id) ?? null,
    channel_name: channelName,
    provider_label: text(raw.provider_label) ?? channelName,
    protocol: normalizeProtocol(raw.protocol),
    base_url: text(raw.base_url) ?? null,
    default_model: activeModel,
    active_model: activeModel,
    ...(typeof raw.can_use_api_channel === 'boolean' ? { can_use_api_channel: raw.can_use_api_channel } : {}),
    ...(typeof raw.can_use_provider_account === 'boolean' ? { can_use_provider_account: raw.can_use_provider_account } : {}),
    ...(detail ? { detail } : {}),
    models: Array.isArray(raw.models) ? (raw.models as ChannelModel[]) : [],
    notices,
  };
}

function normalizeProtocol(value: unknown): ApiProtocol | null {
  return value === 'anthropic-messages' || value === 'openai-responses' || value === 'openai-chat' ? value : null;
}

function normalizeAuth(value: unknown): ApiAuth {
  return value === 'x-api-key' || value === 'none' ? value : 'bearer';
}

function normalizeObserved(value: unknown): AuthObserved | undefined {
  return value === 'present' || value === 'absent' || value === 'unknown' ? value : undefined;
}

function normalizeNativeAccountStatus(value: unknown): ProviderAccountView['native_status'] {
  return value === 'signed_in' || value === 'signed_out' || value === 'unknown' || value === 'overridden_by_channel'
    ? value
    : undefined;
}

function normalizeProviderActiveSource(value: unknown): ProviderActiveSource | undefined {
  return value === 'native_account' || value === 'magpie' || value === 'channel' || value === 'custom_api'
    ? value
    : undefined;
}

function stringList(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((item): item is string => typeof item === 'string' && item.length > 0) : [];
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function segment(value: string) { return encodeURIComponent(value); }
function text(value: unknown) { return typeof value === 'string' && value ? value : undefined; }

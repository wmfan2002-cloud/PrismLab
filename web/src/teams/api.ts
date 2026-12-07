import { ApiError } from '../api';
import { resolveApiUrl } from '../runtimeConnection';
import type {
  ApplyTeamPresetResult,
  TeamPreset,
  TeamPresetAssemblyMode,
  TeamPresetControlMode,
  TeamPresetDefaultReceipt,
  TeamPresetDeleteReceipt,
  TeamPresetInput,
  TeamPresetMember,
  TeamPresetsResponse,
} from './types';

const PRESETS_PATH = '/api/v1/agent-config/team-presets';

/** Client of the saved team presets and the per-project / per-conversation apply/save endpoints. */
export class TeamPresetsApi {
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
    let payload: unknown;
    try { payload = await response.json(); }
    catch { throw new ApiError('invalid_response', '本地服务返回了无法读取的响应，请刷新后核对。', response.ok ? 0 : response.status); }
    if (!response.ok) {
      const error = (payload as { error?: { code?: unknown; message?: unknown } } | null)?.error;
      throw new ApiError(text(error?.code) ?? 'request_failed', text(error?.message) ?? '请求未成功，请刷新状态后重试。', response.status);
    }
    return payload as T;
  }

  async list(signal?: AbortSignal): Promise<TeamPresetsResponse> {
    const raw = await this.request<Record<string, unknown>>(PRESETS_PATH, undefined, 'GET', signal);
    const items = Array.isArray(raw?.items) ? raw.items.map(decodeTeamPreset) : [];
    return {
      default_preset_id: text(raw?.default_preset_id) ?? null,
      items,
    };
  }

  async create(input: TeamPresetInput): Promise<TeamPreset> {
    const raw = await this.request<Record<string, unknown>>(PRESETS_PATH, encodePresetInput(input), 'POST');
    return decodeTeamPreset(raw);
  }

  async update(id: string, input: TeamPresetInput): Promise<TeamPreset> {
    const raw = await this.request<Record<string, unknown>>(`${PRESETS_PATH}/${segment(id)}`, encodePresetInput(input), 'PUT');
    return decodeTeamPreset(raw);
  }

  async remove(id: string): Promise<TeamPresetDeleteReceipt> {
    const raw = await this.request<Record<string, unknown>>(`${PRESETS_PATH}/${segment(id)}`, undefined, 'DELETE');
    const deleted = raw?.deleted === true || raw?.removed === true;
    return {
      id: text(raw?.id) ?? id,
      removed: deleted,
      deleted,
      default_preset_id: text(raw?.default_preset_id) ?? null,
    };
  }

  setDefault(presetId: string | null) {
    return this.request<TeamPresetDefaultReceipt>(`${PRESETS_PATH}/default`, { preset_id: presetId }, 'PUT');
  }

  async applyToConversation(
    projectId: string,
    commandId: string,
    presetId: string,
    conversationId?: string | null,
  ): Promise<ApplyTeamPresetResult> {
    const scope = conversationId
      ? `/api/v1/projects/${segment(projectId)}/conversations/${segment(conversationId)}`
      : `/api/v1/projects/${segment(projectId)}`;
    const raw = await this.request<Record<string, unknown>>(
      `${scope}/team/apply-preset`,
      { command_id: commandId, preset_id: presetId },
      'POST',
    );
    const appliedId = text(raw?.applied_preset_id) ?? text(raw?.preset_id) ?? presetId;
    return {
      command_id: text(raw?.command_id) ?? commandId,
      preset_id: appliedId,
      applied_preset_id: appliedId,
      applied_preset_name: text(raw?.applied_preset_name),
      recommended_coordinator_instance_id: text(raw?.recommended_coordinator_instance_id) ?? null,
      control_mode: normalizeControlMode(raw?.control_mode),
      applied: raw?.applied !== false,
      members: isRecord(raw?.members) ? (raw.members as Record<string, TeamPresetMember>) : {},
      notices: Array.isArray(raw?.notices) ? raw.notices.filter((item): item is string => typeof item === 'string') : [],
    };
  }

  async saveConversationAsPreset(
    projectId: string,
    input: { name: string; description?: string | null },
    conversationId?: string | null,
  ): Promise<TeamPreset> {
    const scope = conversationId
      ? `/api/v1/projects/${segment(projectId)}/conversations/${segment(conversationId)}`
      : `/api/v1/projects/${segment(projectId)}`;
    const raw = await this.request<Record<string, unknown>>(
      `${scope}/team/save-as-preset`,
      { name: input.name, description: input.description ?? null },
      'POST',
    );
    return decodeTeamPreset(raw);
  }
}

export function encodePresetInput(input: TeamPresetInput): Record<string, unknown> {
  return {
    name: input.name,
    description: input.description ?? null,
    coordinator_runtime: input.coordinator_runtime ?? null,
    coordinator_model: input.coordinator_model ?? null,
    control_mode: input.control_mode ?? null,
    parallel_limit: input.parallel_limit ?? null,
    mode: input.mode ?? 'selected',
    members: input.members ?? {},
  };
}

export function decodeTeamPreset(raw: unknown): TeamPreset {
  const obj = isRecord(raw) ? raw : {};
  const createdMs = num(obj.created_at_ms);
  const updatedMs = num(obj.updated_at_ms);
  const createdAt = text(obj.created_at) ?? msToIso(createdMs) ?? new Date().toISOString();
  const updatedAt = text(obj.updated_at) ?? msToIso(updatedMs) ?? createdAt;
  return {
    id: text(obj.id) ?? '',
    name: text(obj.name) ?? '',
    description: text(obj.description) ?? null,
    coordinator_runtime: text(obj.coordinator_runtime) ?? null,
    coordinator_model: text(obj.coordinator_model) ?? null,
    control_mode: normalizeControlMode(obj.control_mode),
    parallel_limit: num(obj.parallel_limit),
    mode: normalizeAssemblyMode(obj.mode),
    members: isRecord(obj.members) ? (obj.members as Record<string, TeamPresetMember>) : {},
    ...(createdMs !== null ? { created_at_ms: createdMs } : {}),
    ...(updatedMs !== null ? { updated_at_ms: updatedMs } : {}),
    created_at: createdAt,
    updated_at: updatedAt,
  };
}

function normalizeControlMode(value: unknown): TeamPresetControlMode | null {
  return value === 'automatic' || value === 'fine' ? value : null;
}

function normalizeAssemblyMode(value: unknown): TeamPresetAssemblyMode {
  return value === 'all_installed' ? 'all_installed' : 'selected';
}

function msToIso(value: number | null): string | null {
  if (value === null || !Number.isFinite(value) || value <= 0) return null;
  try { return new Date(value).toISOString(); } catch { return null; }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function num(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

function segment(value: string) { return encodeURIComponent(value); }
function text(value: unknown) { return typeof value === 'string' && value ? value : undefined; }

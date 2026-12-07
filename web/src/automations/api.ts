import { ApiError } from '../api';
import { resolveApiUrl } from '../runtimeConnection';
import type {
  AutomationControlMode,
  AutomationDeleteReceipt,
  AutomationInput,
  AutomationRunRecord,
  AutomationRunStatus,
  AutomationSchedule,
  AutomationScheduleWire,
  AutomationSessionMode,
  AutomationTask,
  AutomationsResponse,
} from './types';

const BASE_PATH = '/api/v1/automations';
const VALID_HOURLY = new Set([1, 2, 3, 4, 6, 8, 12]);

/** Client of the local automation endpoints; translates cleanly between UI form shapes and the strict Rust wire DTOs. */
export class AutomationsApi {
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

  async list(signal?: AbortSignal): Promise<AutomationsResponse> {
    const raw = await this.request<Record<string, unknown>>(BASE_PATH, undefined, 'GET', signal);
    const items = Array.isArray(raw?.items) ? raw.items.map(decodeAutomationTask) : [];
    const runs = Array.isArray(raw?.runs) ? raw.runs.map(decodeAutomationRun) : [];
    return { items, runs };
  }

  async create(input: AutomationInput): Promise<AutomationTask> {
    const raw = await this.request<Record<string, unknown>>(BASE_PATH, encodeAutomationInput(input), 'POST');
    return decodeAutomationTask(raw);
  }

  async update(id: string, input: AutomationInput): Promise<AutomationTask> {
    const raw = await this.request<Record<string, unknown>>(`${BASE_PATH}/${segment(id)}`, encodeAutomationInput(input), 'PUT');
    return decodeAutomationTask(raw);
  }

  async remove(id: string): Promise<AutomationDeleteReceipt> {
    const raw = await this.request<Record<string, unknown>>(`${BASE_PATH}/${segment(id)}`, undefined, 'DELETE');
    const deleted = raw?.deleted === true || raw?.removed === true;
    return { id: text(raw?.id) ?? id, removed: deleted, deleted };
  }

  async toggle(id: string, enabled: boolean): Promise<AutomationTask> {
    const raw = await this.request<Record<string, unknown>>(`${BASE_PATH}/${segment(id)}/toggle`, { enabled }, 'POST');
    return decodeAutomationTask(raw);
  }

  async runNow(id: string): Promise<AutomationRunRecord> {
    const raw = await this.request<Record<string, unknown>>(`${BASE_PATH}/${segment(id)}/run`, {}, 'POST');
    const runPayload = isRecord(raw?.run) ? raw.run : raw;
    return decodeAutomationRun(runPayload);
  }

  async markRead(id: string): Promise<AutomationTask> {
    const raw = await this.request<Record<string, unknown>>(`${BASE_PATH}/${segment(id)}/mark-read`, {}, 'POST');
    return decodeAutomationTask(raw);
  }
}

export function encodeScheduleWire(schedule: AutomationSchedule, expression?: string | null): AutomationScheduleWire {
  const expr = (expression ?? '').trim();
  switch (schedule) {
    case 'manual':
      return { kind: 'manual' };
    case 'daily':
      return { kind: 'daily', time: /^\d{2}:\d{2}$/.test(expr) ? expr : '09:00' };
    case 'weekdays':
      return { kind: 'weekdays', time: /^\d{2}:\d{2}$/.test(expr) ? expr : '09:00' };
    case 'weekly': {
      const [dayPart = '', timePart = '09:00'] = expr.split('@');
      const days = Array.from(
        new Set(
          dayPart
            .split(',')
            .map(token => Number(token.trim()))
            .filter(day => Number.isInteger(day) && day >= 0 && day <= 6),
        ),
      );
      return {
        kind: 'weekly',
        days: days.length > 0 ? days : [1],
        time: /^\d{2}:\d{2}$/.test(timePart.trim()) ? timePart.trim() : '09:00',
      };
    }
    case 'hourly': {
      const parsed = Number(expr.match(/(\d+)/)?.[1] ?? '1');
      const every_hours = VALID_HOURLY.has(parsed) ? parsed : 1;
      return { kind: 'hourly', every_hours };
    }
    case 'interval': {
      const match = expr.match(/^(\d+)\s*([mh])?$/i);
      const count = match ? Number(match[1]) : 30;
      const isHours = match?.[2]?.toLowerCase() === 'h';
      const every_minutes = Math.max(5, Math.min(10080, isHours ? count * 60 : count));
      return { kind: 'interval', every_minutes };
    }
    case 'once': {
      const parsedMs = /^\d+$/.test(expr) ? Number(expr) : Date.parse(expr);
      const run_at_ms = Number.isFinite(parsedMs) ? Math.round(parsedMs) : Date.now() + 60 * 60 * 1000;
      return { kind: 'once', run_at_ms };
    }
    case 'cron':
      return { kind: 'cron', expression: expr || '0 9 * * 1-5' };
  }
}

export function decodeScheduleWire(raw: unknown, fallbackExpression?: string | null): {
  schedule: AutomationSchedule;
  schedule_expression: string | null;
} {
  if (typeof raw === 'string') {
    return { schedule: normalizeScheduleKind(raw), schedule_expression: fallbackExpression ?? null };
  }
  if (!isRecord(raw) || typeof raw.kind !== 'string') {
    return { schedule: 'manual', schedule_expression: fallbackExpression ?? null };
  }
  const kind = normalizeScheduleKind(raw.kind);
  switch (kind) {
    case 'manual':
      return { schedule: 'manual', schedule_expression: null };
    case 'daily':
    case 'weekdays':
      return { schedule: kind, schedule_expression: text(raw.time) ?? '09:00' };
    case 'weekly': {
      const days = Array.isArray(raw.days) ? raw.days.filter(d => typeof d === 'number') : [1];
      const time = text(raw.time) ?? '09:00';
      return { schedule: 'weekly', schedule_expression: `${days.join(',') || '1'}@${time}` };
    }
    case 'hourly': {
      const hours = typeof raw.every_hours === 'number' && raw.every_hours >= 1 ? Math.round(raw.every_hours) : 1;
      return { schedule: 'hourly', schedule_expression: `${hours}h` };
    }
    case 'interval': {
      const mins = typeof raw.every_minutes === 'number' && raw.every_minutes >= 1 ? Math.round(raw.every_minutes) : 30;
      return {
        schedule: 'interval',
        schedule_expression: mins >= 60 && mins % 60 === 0 ? `${mins / 60}h` : `${mins}m`,
      };
    }
    case 'once': {
      const ms = typeof raw.run_at_ms === 'number' ? raw.run_at_ms : null;
      return { schedule: 'once', schedule_expression: msToIso(ms) };
    }
    case 'cron':
      return { schedule: 'cron', schedule_expression: text(raw.expression) ?? '' };
  }
}

export function encodeAutomationInput(input: AutomationInput): Record<string, unknown> {
  const payload: Record<string, unknown> = {
    title: input.name.trim(),
    enabled: input.enabled ?? true,
    schedule: encodeScheduleWire(input.schedule, input.schedule_expression),
    project_id: input.project_id ?? null,
    session_mode: input.session_mode,
    reuse_conversation_id: input.reuse_conversation_id ?? input.conversation_id ?? null,
    team_preset_id: input.team_preset_id ?? null,
    coordinator_runtime: input.coordinator_runtime ?? null,
    coordinator_model: input.coordinator_model ?? null,
    control_mode: input.control_mode,
    prompt: input.prompt,
  };
  return payload;
}

export function decodeAutomationTask(raw: unknown): AutomationTask {
  const obj = isRecord(raw) ? raw : {};
  const decoded = decodeScheduleWire(obj.schedule, text(obj.schedule_expression) ?? null);
  const name = text(obj.title) ?? text(obj.name) ?? '';
  const reuseConv = text(obj.reuse_conversation_id) ?? text(obj.conversation_id) ?? null;
  const lastRunAt = text(obj.last_run_at) ?? msToIso(num(obj.last_fired_at_ms));
  const nextRunAt = text(obj.next_run_at) ?? msToIso(num(obj.next_run_at_ms));
  const createdAt = text(obj.created_at) ?? msToIso(num(obj.created_at_ms)) ?? new Date().toISOString();
  const updatedAt = text(obj.updated_at) ?? msToIso(num(obj.updated_at_ms)) ?? createdAt;
  return {
    id: text(obj.id) ?? '',
    name,
    title: name,
    description: text(obj.description) ?? null,
    schedule: decoded.schedule,
    schedule_expression: decoded.schedule_expression,
    timezone: text(obj.timezone) ?? null,
    session_mode: normalizeSessionMode(obj.session_mode),
    control_mode: normalizeControlMode(obj.control_mode),
    enabled: obj.enabled !== false,
    prompt: typeof obj.prompt === 'string' ? obj.prompt : '',
    project_id: text(obj.project_id) ?? null,
    conversation_id: reuseConv,
    reuse_conversation_id: reuseConv,
    team_preset_id: text(obj.team_preset_id) ?? null,
    coordinator_runtime: text(obj.coordinator_runtime) ?? null,
    coordinator_model: text(obj.coordinator_model) ?? null,
    unread: obj.unread === true,
    last_run_at: lastRunAt,
    next_run_at: nextRunAt,
    last_outcome: text(obj.last_outcome) ?? null,
    created_at: createdAt,
    updated_at: updatedAt,
  };
}

export function decodeAutomationRun(raw: unknown): AutomationRunRecord {
  const obj = isRecord(raw) ? raw : {};
  const id = text(obj.run_id) ?? text(obj.id) ?? '';
  const startedAt = text(obj.started_at) ?? msToIso(num(obj.started_at_ms));
  const finishedAt = text(obj.finished_at) ?? msToIso(num(obj.finished_at_ms));
  const createdAt = text(obj.created_at) ?? msToIso(num(obj.scheduled_for_ms)) ?? startedAt ?? undefined;
  return {
    id,
    run_id: id,
    automation_id: text(obj.automation_id) ?? '',
    trigger: obj.trigger === 'manual' ? 'manual' : obj.trigger === 'schedule' ? 'schedule' : undefined,
    status: normalizeRunStatus(obj.status),
    skip_reason: text(obj.skip_reason) ?? null,
    project_id: text(obj.project_id) ?? null,
    started_at: startedAt,
    finished_at: finishedAt,
    error: text(obj.error) ?? null,
    conversation_id: text(obj.conversation_id) ?? null,
    task_id: text(obj.task_id) ?? null,
    ...(createdAt ? { created_at: createdAt } : {}),
  };
}

function normalizeScheduleKind(value: string): AutomationSchedule {
  switch (value) {
    case 'manual':
    case 'once':
    case 'interval':
    case 'hourly':
    case 'daily':
    case 'weekdays':
    case 'weekly':
    case 'cron':
      return value;
    default:
      return 'manual';
  }
}

function normalizeSessionMode(value: unknown): AutomationSessionMode {
  return value === 'reuse_conversation' ? 'reuse_conversation' : 'new_conversation';
}

function normalizeControlMode(value: unknown): AutomationControlMode {
  return value === 'automatic' ? 'automatic' : 'fine';
}

function normalizeRunStatus(value: unknown): AutomationRunStatus {
  switch (value) {
    case 'queued':
    case 'started':
    case 'running':
    case 'succeeded':
    case 'completed':
    case 'failed':
    case 'cancelled':
    case 'skipped':
    case 'missed':
    case 'awaiting_approval':
      return value;
    default:
      return 'started';
  }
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

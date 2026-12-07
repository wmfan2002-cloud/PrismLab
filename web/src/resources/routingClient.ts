import { ApiClient, ApiError, asApiError } from '../api';
import { whileBusy } from './useNativeMcpMode';
import type { ResourceRouting } from './types';

export const SKILLS_AUTO_ROUTING_KEY = 'prismlab.resources.skillsAutoRouting';
const ROUTING_CHANGED_EVENT = 'prismlab:resource-routing-changed';

export type BatchRouteRequest =
  | { kind: 'skill'; action: 'reset_defaults' }
  | { kind: 'skill'; action: 'enable' | 'disable'; ids?: string[] }
  | { kind: 'mcp'; action: 'enable' | 'disable'; ids?: string[] };

export function notifyResourceRoutingChanged(routing?: ResourceRouting): void {
  if (typeof window === 'undefined') return;
  window.dispatchEvent(new CustomEvent<ResourceRouting | undefined>(ROUTING_CHANGED_EVENT, { detail: routing }));
}

export function subscribeResourceRoutingChanged(listener: (routing?: ResourceRouting) => void): () => void {
  if (typeof window === 'undefined') return () => {};
  const handler = (event: Event) => listener((event as CustomEvent<ResourceRouting | undefined>).detail);
  window.addEventListener(ROUTING_CHANGED_EVENT, handler);
  return () => window.removeEventListener(ROUTING_CHANGED_EVENT, handler);
}

export function readLocalSkillsAutoRouting(): boolean | null {
  try {
    const raw = window.localStorage.getItem(SKILLS_AUTO_ROUTING_KEY);
    if (raw === 'true') return true;
    if (raw === 'false') return false;
    return null;
  } catch {
    return null;
  }
}

export function writeLocalSkillsAutoRouting(enabled: boolean): void {
  try {
    window.localStorage.setItem(SKILLS_AUTO_ROUTING_KEY, enabled ? 'true' : 'false');
  } catch {
    /* Storage disabled: caller still holds in-memory state. */
  }
}

export function clearLocalSkillsAutoRouting(): void {
  try {
    window.localStorage.removeItem(SKILLS_AUTO_ROUTING_KEY);
  } catch {
    /* Ignore storage access restrictions. */
  }
}

export function resolveSkillsAutoRouting(routing: ResourceRouting | null): {
  enabled: boolean;
  source: 'server' | 'local' | 'default';
} {
  if (typeof routing?.skills_auto_routing === 'boolean') {
    return { enabled: routing.skills_auto_routing, source: 'server' };
  }
  const local = readLocalSkillsAutoRouting();
  if (local !== null) {
    return { enabled: local, source: 'local' };
  }
  return { enabled: true, source: 'default' };
}

async function putJson(
  api: ApiClient,
  path: string,
  body: unknown,
): Promise<{ status: number; ok: boolean; payload: unknown }> {
  const controller = new AbortController();
  let timedOut = false;
  const timeout = window.setTimeout(() => {
    timedOut = true;
    controller.abort();
  }, 12000);
  let response: Response;
  try {
    response = await api.transport(`${api.baseUrl}${path}`, {
      method: 'PUT',
      headers: {
        Authorization: `Bearer ${api.token}`,
        'Content-Type': 'application/json',
      },
      cache: 'no-store',
      credentials: 'omit',
      signal: controller.signal,
      body: JSON.stringify(body),
    });
  } catch {
    window.clearTimeout(timeout);
    if (timedOut) throw new ApiError('request_timeout', '本地服务响应超时，请稍后重试。', 0);
    throw asApiError(null);
  }
  let payload: unknown = null;
  try {
    payload = await response.json();
  } catch {
    payload = null;
  } finally {
    window.clearTimeout(timeout);
  }
  return { status: response.status, ok: response.ok, payload };
}

function errorFromPayload(payload: unknown, status: number, fallback: string): ApiError {
  const err = (payload as { error?: { code?: string; message?: string } } | null)?.error;
  return new ApiError(err?.code ?? 'request_failed', err?.message ?? fallback, status);
}

/**
 * Updates global Skill auto-routing via `PUT /api/v1/agent-config/resources/routing`.
 * If the running service does not yet accept `skills_auto_routing` (400/404/405/422 or omitted in reply),
 * gracefully persists the preference locally so the toggle works immediately and syncs once backend lands.
 */
export async function setSkillsAutoRouting(
  api: ApiClient,
  enabled: boolean,
): Promise<{ routing: ResourceRouting | null; persisted: 'server' | 'local' }> {
  const result = await whileBusy(async () => {
    const res = await putJson(api, '/agent-config/resources/routing', { skills_auto_routing: enabled });
    if (!res.ok) {
      if (res.status === 400 || res.status === 404 || res.status === 405 || res.status === 422) {
        return { kind: 'fallback' as const };
      }
      throw errorFromPayload(res.payload, res.status, 'Skill 全局路由方式未能更新，请重试。');
    }
    return { kind: 'ok' as const, routing: res.payload as ResourceRouting | null };
  });

  if (result.kind === 'fallback') {
    writeLocalSkillsAutoRouting(enabled);
    notifyResourceRoutingChanged(undefined);
    return { routing: null, persisted: 'local' };
  }

  const serverRouting = result.routing;
  if (serverRouting && typeof serverRouting.skills_auto_routing === 'boolean') {
    clearLocalSkillsAutoRouting();
    notifyResourceRoutingChanged(serverRouting);
    return { routing: serverRouting, persisted: 'server' };
  }

  writeLocalSkillsAutoRouting(enabled);
  const merged = serverRouting ? { ...serverRouting, skills_auto_routing: enabled } : null;
  notifyResourceRoutingChanged(merged ?? undefined);
  return { routing: merged, persisted: 'local' };
}

/**
 * Applies a global batch routing action via `PUT /api/v1/agent-config/resources/routing/batch`,
 * falling back cleanly to per-resource `api.routeResource` calls if the batch endpoint is unavailable (400/404/405).
 */
export async function batchRouteResources(
  api: ApiClient,
  request: BatchRouteRequest,
  fallbackIds: string[] = [],
): Promise<{ routing: ResourceRouting | null; updatedCount: number; failedIds: string[] }> {
  const result = await whileBusy(async () => {
    const res = await putJson(api, '/agent-config/resources/routing/batch', request);
    if (!res.ok) {
      if (res.status === 400 || res.status === 404 || res.status === 405) {
        return { kind: 'fallback' as const };
      }
      throw errorFromPayload(res.payload, res.status, '批量更新资源状态失败，请重试。');
    }
    return { kind: 'ok' as const, routing: res.payload as ResourceRouting | null };
  });

  if (result.kind === 'ok') {
    notifyResourceRoutingChanged(result.routing ?? undefined);
    return { routing: result.routing, updatedCount: fallbackIds.length, failedIds: [] };
  }

  const targetEnabled = request.action !== 'disable';
  const failedIds: string[] = [];
  let updatedCount = 0;
  let lastRouting: ResourceRouting | null = null;
  for (const id of fallbackIds) {
    try {
      lastRouting = await whileBusy(() => api.routeResource(id, request.kind, targetEnabled));
      updatedCount += 1;
    } catch {
      failedIds.push(id);
    }
  }
  notifyResourceRoutingChanged(lastRouting ?? undefined);
  return { routing: lastRouting, updatedCount, failedIds };
}

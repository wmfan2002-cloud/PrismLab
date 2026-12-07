import { asApiError, type ApiClient } from '../api';
import type { AgentInstance, ProjectSnapshot } from './types';

export function isVersionConflict(error: unknown): boolean {
  return asApiError(error).code === 'version_conflict';
}

/**
 * Retries a project-level command at most once when a background engine tick
 * advances `project.version` between render and submit.
 * `prepareRetry` verifies the fresh snapshot still matches the user's intent
 * (returning `null` to decline retrying and rethrow the original conflict).
 */
export async function retryOnceOnProjectConflict<T>(
  api: ApiClient,
  projectId: string,
  initial: () => Promise<T>,
  prepareRetry: (fresh: ProjectSnapshot) => (() => Promise<T>) | null,
  onFreshSnapshot?: (fresh: ProjectSnapshot) => void,
): Promise<T> {
  try {
    return await initial();
  } catch (error) {
    if (!isVersionConflict(error)) throw error;
    const fresh = await api.project(projectId);
    onFreshSnapshot?.(fresh);
    const retry = prepareRetry(fresh);
    if (!retry) throw error;
    return retry();
  }
}

/**
 * Retries an instance-level write at most once when a background refresh
 * advances `instance.version` without changing the runtime.
 */
export async function retryOnceOnInstanceConflict<T>(
  api: ApiClient,
  projectId: string,
  instanceId: string,
  initial: () => Promise<T>,
  prepareRetry: (fresh: AgentInstance) => (() => Promise<T>) | null,
): Promise<T> {
  try {
    return await initial();
  } catch (error) {
    if (!isVersionConflict(error)) throw error;
    const directory = await api.instances(projectId);
    const fresh = directory.items.find(item => item.instance_id === instanceId);
    if (!fresh) throw error;
    const retry = prepareRetry(fresh);
    if (!retry) throw error;
    return retry();
  }
}

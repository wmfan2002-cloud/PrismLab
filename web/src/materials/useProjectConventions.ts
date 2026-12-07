import { useCallback, useEffect, useRef, useState } from 'react';
import { ApiClient, ApiError, asApiError } from '../api';
import { usePushDrivenRefresh } from '../events/serviceEventStream';
import { useLatest } from '../chat/useCommand';
import type { ProjectConventions } from './types';

/** Convention decisions have their own persisted records, independent of the Lab activity version. */
export function useProjectConventions(api: ApiClient, projectId: string, connected: boolean, onFailure: (error: ApiError) => void) {
  const key = JSON.stringify([projectId, api.conversationId ?? null]);
  const [saved, setSaved] = useState<{ key: string; value: ProjectConventions } | null>(null);
  const [status, setStatus] = useState<{ key: string; loading: boolean; error: string }>({ key, loading: false, error: '' });
  const failure = useLatest(onFailure); const epoch = useRef(0); const inFlight = useRef(false); const pending = useRef<Promise<void> | null>(null);
  const refresh = useCallback((): Promise<void> => {
    if (!connected || !api.conversationId) return Promise.resolve();
    if (inFlight.current && pending.current) return pending.current;
    const expected = epoch.current; inFlight.current = true;
    setStatus({ key, loading: true, error: '' });
    const operation = (async () => {
      try {
        const value = await api.knowledge(projectId).conventions();
        if (value.conversation_id !== api.conversationId) throw new ApiError('convention_scope_mismatch', '返回的项目约定不属于本对话，请重新读取。');
        if (epoch.current === expected) setSaved({ key, value });
      } catch (failed) {
        if (epoch.current === expected) {
          const next = asApiError(failed); setStatus({ key, loading: false, error: next.message }); failure.current(next);
        }
        throw failed;
      } finally {
        if (epoch.current === expected) { inFlight.current = false; pending.current = null; setStatus(current => current.key === key ? { ...current, loading: false } : current); }
      }
    })();
    pending.current = operation; return operation;
  }, [api, projectId, key, connected, failure]);
  useEffect(() => {
    epoch.current++; inFlight.current = false; pending.current = null;
    if (!connected || !api.conversationId) { setStatus({ key, loading: false, error: '' }); return; }
    return () => { epoch.current++; inFlight.current = false; pending.current = null; };
  }, [refresh, api.conversationId, connected, key]);
  usePushDrivenRefresh({
    enabled: connected && !!api.conversationId,
    scopeKey: refresh,
    onRefresh: () => refresh().catch(() => {}),
    topics: ['conversation', 'projects'],
    match: (topic, payload) => {
      if (topic === 'resync') return true;
      if (topic === 'conversation') return (payload as { project_id: string }).project_id === projectId;
      if (topic === 'projects') {
        const target = (payload as { project_id?: string }).project_id;
        return !target || target === projectId;
      }
      return false;
    },
    debounceMs: 600,
    liveFallbackMs: 45_000,
    fallbackMs: 10_000,
  });
  const accept = useCallback((value: ProjectConventions) => {
    if (value.conversation_id !== api.conversationId) return;
    // Discard a GET that started before this committed decision response.
    epoch.current++; inFlight.current = false; pending.current = null; setSaved({ key, value }); setStatus({ key, loading: false, error: '' });
  }, [api.conversationId, key]);
  return { data: saved?.key === key ? saved.value : null, loading: status.key === key && status.loading,
    error: status.key === key ? status.error : '', refresh, accept };
}

export type ProjectConventionState = ReturnType<typeof useProjectConventions>;

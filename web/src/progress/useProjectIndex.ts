import { useCallback, useEffect, useRef, useState, type Dispatch, type SetStateAction } from 'react';
import { ApiClient, ApiError, asApiError, type TaskSummary } from '../api';
import { usePushDrivenRefresh } from '../events/serviceEventStream';
import { useLatest } from '../chat/useCommand';
import type { MaterialView } from '../materials/types';
import type { PlanView } from '../customization/types';

export type IndexState<T> = { items: T[]; complete: boolean; loading: boolean; error: string; refreshedAt: number | null };
const empty = <T,>(): IndexState<T> => ({ items: [], complete: false, loading: false, error: '', refreshedAt: null });

/** A complete traversal, not the first page, defines a project index. Versions never go backwards. */
function reconcile<T extends { version: string }>(previous: T[], incoming: T[], id: (item: T) => string): T[] {
  const known = new Map(previous.map(item => [id(item), item]));
  const next = new Map<string, T>();
  for (const item of incoming) {
    const old = next.get(id(item)) ?? known.get(id(item));
    next.set(id(item), old && BigInt(old.version) > BigInt(item.version) ? old : item);
  }
  return [...next.values()];
}

/** Read-only, independently refreshed task/material/plan indices. Never joins the chat's three-second poll. */
export function useProjectIndex(api: ApiClient, projectId: string, enabled: boolean, onFailure: (error: ApiError) => void) {
  const [tasks, setTasks] = useState<IndexState<TaskSummary>>(empty);
  const [materials, setMaterials] = useState<IndexState<MaterialView>>(empty);
  const [plans, setPlans] = useState<IndexState<PlanView>>(empty);
  const scope = useRef({ api, projectId });
  const generation = useRef(0); const flight = useRef(false); const failure = useLatest(onFailure);
  const refresh = useCallback(async () => {
    if (!enabled || flight.current || document.visibilityState === 'hidden') return;
    const expected = generation.current; flight.current = true;
    async function read<T extends { version: string }>(
      fetchPage: (after?: string) => Promise<{ items: T[]; next_after: string | null }>,
      set: Dispatch<SetStateAction<IndexState<T>>>, id: (item: T) => string,
    ) {
      const valid = () => generation.current === expected;
      set(current => ({ ...current, loading: true, error: '' }));
      let items: T[] = []; let after: string | null = null;
      const cursors = new Set<string>();
      try {
        do {
          const page = await fetchPage(after ?? undefined); if (!valid()) return;
          items = reconcile(items, [...items, ...page.items], id);
          set(current => current.complete ? current : { ...current, items: reconcile(current.items, items, id) });
          after = page.next_after;
          if (after !== null && cursors.has(after)) throw new ApiError('invalid_cursor', '分页游标未推进，请重新读取项目索引。', 422);
          if (after !== null) cursors.add(after);
        } while (after !== null);
      } catch (error) {
        if (valid()) { const next = asApiError(error); set(current => ({ ...current, loading: false, error: next.message })); failure.current(next); }
        return;
      }
      if (valid()) set(current => ({ items: reconcile(current.items, items, id), complete: true, loading: false, error: '', refreshedAt: Date.now() }));
    }
    const taskApi = api.forProject(projectId);
    await Promise.all([
      read(after => taskApi.tasks(after), setTasks, item => item.id),
      read(after => api.materials(projectId, after), setMaterials, item => item.material_id),
      read(async () => ({ ...await api.plans(projectId), next_after: null }), setPlans, item => item.plan_id),
    ]);
    if (generation.current === expected) flight.current = false;
  }, [api, projectId, enabled, failure]);
  useEffect(() => {
    generation.current++; flight.current = false;
    if (scope.current.api !== api || scope.current.projectId !== projectId) {
      scope.current = { api, projectId }; setTasks(empty()); setMaterials(empty()); setPlans(empty());
    }
    if (!enabled) { setTasks(current => ({ ...current, loading: false })); setMaterials(current => ({ ...current, loading: false })); setPlans(current => ({ ...current, loading: false })); return; }
    return () => { generation.current++; flight.current = false; };
  }, [api, projectId, enabled, refresh]);
  usePushDrivenRefresh({
    enabled,
    scopeKey: refresh,
    onRefresh: refresh,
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
    debounceMs: 800,
    liveFallbackMs: 45_000,
    fallbackMs: 15_000,
  });
  const current = scope.current.api === api && scope.current.projectId === projectId;
  return { tasks: current ? tasks : empty<TaskSummary>(), materials: current ? materials : empty<MaterialView>(), plans: current ? plans : empty<PlanView>(), refresh };
}

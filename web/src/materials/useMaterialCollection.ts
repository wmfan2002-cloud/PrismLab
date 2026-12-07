import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ApiClient, ApiError, asApiError } from '../api';
import { usePushDrivenRefresh } from '../events/serviceEventStream';
import { useLatest } from '../chat/useCommand';
import type { MaterialPage, MaterialView } from './types';

type Scope = { api: ApiClient; projectId: string };
type ReadMode = 'refresh' | 'more' | 'search';
type Collection = {
  scope: Scope; page: MaterialPage; loaded: boolean; loading: ReadMode | null;
  error: string; failedMode: 'refresh' | 'more' | null;
};
const EMPTY: MaterialPage = { items: [], total: 0, next_after: null };
const emptyCollection = (scope: Scope): Collection => ({ scope, page: EMPTY, loaded: false, loading: null, error: '', failedMode: null });

function mergeMaterials(current: MaterialView[], next: MaterialView[]) {
  const result = new Map(current.map(item => [item.material_id, item]));
  for (const item of next) {
    const previous = result.get(item.material_id);
    if (!previous || BigInt(item.version) >= BigInt(previous.version)) result.set(item.material_id, item);
  }
  return [...result.values()].sort((a, b) => BigInt(a.created_at_ms) === BigInt(b.created_at_ms) ? a.material_id.localeCompare(b.material_id) : BigInt(a.created_at_ms) > BigInt(b.created_at_ms) ? -1 : 1);
}

/** Both material indexes keep their loaded ID range; search extends it a page at a time. */
export function useMaterialCollection({ api, projectId, connected, active = true, searching = false, onFailure }: {
  api: ApiClient; projectId: string; connected: boolean; active?: boolean; searching?: boolean; onFailure: (error: ApiError) => void;
}) {
  const scope = useMemo<Scope>(() => ({ api, projectId }), [api, projectId]);
  const [snapshot, setSnapshot] = useState<Collection>(() => emptyCollection(scope));
  const current = snapshot.scope === scope ? snapshot : emptyCollection(scope);
  const state = useLatest(current); const currentScope = useLatest(scope);
  const enabled = connected && active; const available = useLatest(enabled); const search = useLatest(searching); const failure = useLatest(onFailure);
  const generation = useRef(0); const searchGeneration = useRef(0);
  const flight = useRef<object | null>(null);
  const [reloadRequested, setReloadRequested] = useState(false); const reload = useLatest(reloadRequested);
  const update = useCallback((change: (value: Collection) => Collection) => {
    const next = change(state.current); state.current = next; setSnapshot(next);
  }, [state]);
  const read = useCallback(async (mode: ReadMode, explicit = false) => {
    if (!available.current || currentScope.current !== scope || flight.current || (!explicit && state.current.error)) return;
    if (mode !== 'refresh' && !state.current.page.next_after) return;
    const request = {}; const expected = generation.current; const expectedSearch = searchGeneration.current;
    flight.current = request;
    const live = () => flight.current === request && expected === generation.current && currentScope.current === scope && available.current;
    const wanted = () => mode !== 'search' || search.current && expectedSearch === searchGeneration.current;
    update(value => ({ ...value, loading: mode, error: '', failedMode: null }));
    const boundary = state.current.page.items.reduce((last, item) => item.material_id > last ? item.material_id : last, '');
    let cursor = mode === 'refresh' ? undefined : state.current.page.next_after!;
    let incoming: MaterialView[] = [];
    try {
      do {
        const after = cursor; const page = await api.materials(projectId, after);
        if (!live() || !wanted()) return;
        if (after && page.next_after && page.next_after <= after) throw new ApiError('invalid_material_page', '资料分页未向后推进，请重新读取。', 409);
        cursor = page.next_after ?? undefined;
        if (mode === 'refresh') {
          // Refresh through the previously loaded ID boundary using fresh cursors.
          // Publish together so a failed later page leaves the previous list intact.
          incoming = mergeMaterials(incoming, page.items);
          if (cursor && cursor < boundary) continue;
          update(value => ({ ...value, page: { ...page, items: mergeMaterials(value.page.items, incoming) }, loaded: true }));
          break;
        }
        update(value => ({ ...value, page: { ...page, items: mergeMaterials(value.page.items, page.items) }, loaded: true }));
      } while (cursor && (mode === 'refresh' || mode === 'search' && wanted() && !reload.current));
    } catch (failed) {
      if (live() && wanted()) {
        const error = asApiError(failed);
        update(value => ({ ...value, error: error.message, failedMode: mode === 'refresh' ? 'refresh' : 'more' }));
        failure.current(error);
      }
    } finally {
      if (flight.current === request) {
        flight.current = null;
        update(value => ({ ...value, loading: null }));
      }
    }
  }, [api, projectId, scope, state, currentScope, available, search, reload, update, failure]);

  useEffect(() => {
    generation.current++; flight.current = null;
    update(value => ({ ...value, loading: null }));
    if (!enabled) return;
    const requested = reload.current; reload.current = false; setReloadRequested(false);
    void read('refresh', requested);
    return () => { generation.current++; flight.current = null; };
  }, [scope, enabled, read, reload, update]);
  usePushDrivenRefresh({
    enabled,
    scopeKey: scope,
    immediate: false,
    onRefresh: () => read('refresh'),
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
    fallbackMs: 8_000,
    shouldAutoRefresh: () => !reload.current && !(search.current && state.current.page.next_after),
  });
  useEffect(() => { reload.current = false; setReloadRequested(false); }, [scope, reload]);
  useEffect(() => () => { searchGeneration.current++; }, [searching]);
  useEffect(() => {
    if (!enabled || !reloadRequested || flight.current) return;
    reload.current = false; setReloadRequested(false); void read('refresh', true);
  }, [enabled, reloadRequested, current.loading, read, reload]);
  useEffect(() => {
    if (enabled && searching && current.loaded && current.page.next_after && !current.loading && !current.error && !reloadRequested) void read('search');
  }, [enabled, searching, current.loaded, current.page.next_after, current.loading, current.error, reloadRequested, read]);

  const refresh = useCallback(() => { reload.current = true; setReloadRequested(true); }, [reload]);
  const loadMore = useCallback(() => {
    if (state.current.failedMode === 'refresh') refresh(); else void read('more', true);
  }, [state, read, refresh]);
  const retry = useCallback(() => {
    const mode = state.current.failedMode ?? 'refresh';
    if (mode === 'refresh') refresh(); else void read(search.current ? 'search' : 'more', true);
  }, [state, search, read, refresh]);
  const acceptSaved = useCallback((value: MaterialView) => {
    if (currentScope.current !== scope) return;
    update(current => ({ ...current, page: { ...current.page, items: mergeMaterials(current.page.items, [value]), total: current.page.total + (value.version === '1' && !current.page.items.some(item => item.material_id === value.material_id) ? 1 : 0) } }));
    refresh();
  }, [scope, currentScope, update, refresh]);
  return {
    page: current.page, loaded: current.loaded, loading: current.loading === 'refresh', loadingMore: current.loading === 'more' || current.loading === 'search',
    error: current.error, refresh, loadMore, retry, acceptSaved,
  };
}

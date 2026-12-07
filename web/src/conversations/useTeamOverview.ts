import { useCallback, useEffect, useRef, useState } from 'react';
import { ApiClient, ApiError, asApiError } from '../api';
import { useLatest } from '../chat/useCommand';
import type { PublishedMaterial } from '../materials/types';
import { subscribeTeamOverview, type TeamOverviewSubscription } from './teamOverviewStore';
import type { TeamOverviewItem } from './types';

type ReadState<T> = { items: T[]; loaded: boolean; loading: boolean; error: string; updatedAt: number | null };
type ScopedReadState<T> = ReadState<T> & { api: ApiClient; projectId: string };
const empty = <T>(): ReadState<T> => ({ items: [], loaded: false, loading: false, error: '', updatedAt: null });
const scopedEmpty = <T>(api: ApiClient, projectId: string): ScopedReadState<T> => ({ ...empty<T>(), api, projectId });

/** User-only orientation. No private team feeds, opening commands or Agent tools. */
export function useTeamOverview(api: ApiClient, projectId: string, connected: boolean, onFailure: (error: ApiError) => void) {
  const failure = useLatest(onFailure);
  const [teamsState, setTeams] = useState<ScopedReadState<TeamOverviewItem>>(() => scopedEmpty(api, projectId));
  const [materialsState, setMaterials] = useState<ScopedReadState<PublishedMaterial>>(() => scopedEmpty(api, projectId));
  const [materialsRevision, setMaterialsRevision] = useState(0);
  const subscriptionRef = useRef<TeamOverviewSubscription | null>(null);
  useEffect(() => { setTeams(scopedEmpty(api, projectId)); setMaterials(scopedEmpty(api, projectId)); }, [api, projectId]);
  useEffect(() => {
    if (!connected) {
      subscriptionRef.current = null;
      setTeams(current => current.loading ? { ...current, loading: false } : current);
      return;
    }
    let alive = true;
    const subscription = subscribeTeamOverview(api, projectId, {
      intervalMs: 5000,
      background: false,
      onLoadingChange(loading) {
        if (alive) setTeams(current => (current.api === api && current.projectId === projectId && current.loading === loading) ? current : { ...(current.api === api && current.projectId === projectId ? current : scopedEmpty(api, projectId)), loading });
      },
      onData(result, receivedAt) {
        if (!alive) return;
        if (result.project_id !== projectId || result.items.some(item => item.project_id !== projectId)) {
          const mismatch = new ApiError('project_scope_mismatch', '返回的团队概览不属于这个项目，请重新读取。', 409);
          setTeams(current => ({ ...(current.api === api && current.projectId === projectId ? current : scopedEmpty(api, projectId)), loading: false, error: mismatch.message }));
          failure.current(mismatch);
          return;
        }
        setTeams({ api, projectId, items: result.items, loaded: true, loading: false, error: '', updatedAt: receivedAt });
      },
      onError(error) {
        if (!alive) return;
        setTeams(current => ({ ...(current.api === api && current.projectId === projectId ? current : scopedEmpty(api, projectId)), loading: false, error: error.message }));
        failure.current(error);
      },
    });
    subscriptionRef.current = subscription;
    return () => {
      alive = false;
      subscriptionRef.current = null;
      subscription.unsubscribe();
    };
  }, [api, projectId, connected, failure]);
  useEffect(() => {
    if (!connected) {
      setMaterials(current => current.loading ? { ...current, loading: false } : current);
      return;
    }
    let alive = true;
    setMaterials(current => ({ ...(current.api === api && current.projectId === projectId ? current : scopedEmpty(api, projectId)), loading: true }));
    api.publishedMaterials(projectId).then(result => {
      if (alive) setMaterials({ api, projectId, items: result.items, loaded: true, loading: false, error: '', updatedAt: Date.now() });
    }).catch(err => {
      if (alive) { const next = asApiError(err); setMaterials(current => ({ ...(current.api === api && current.projectId === projectId ? current : scopedEmpty(api, projectId)), loading: false, error: next.message })); failure.current(next); }
    });
    return () => { alive = false; };
  }, [api, projectId, connected, materialsRevision, failure]);
  const refresh = useCallback(() => {
    void subscriptionRef.current?.refresh();
    setMaterialsRevision(value => value + 1);
  }, []);
  const teams: ReadState<TeamOverviewItem> = teamsState.api === api && teamsState.projectId === projectId
    ? teamsState
    : { ...empty<TeamOverviewItem>(), loading: connected };
  const materials: ReadState<PublishedMaterial> = materialsState.api === api && materialsState.projectId === projectId
    ? materialsState
    : { ...empty<PublishedMaterial>(), loading: connected };
  return { teams, materials, refresh };
}

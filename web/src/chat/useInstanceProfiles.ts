import { useEffect, useRef, useState } from 'react';
import { asApiError, type ApiClient, type ApiError } from '../api';
import type { AgentInstance, NativeProfileState } from './types';

type ProfileRead = { key: string; profile?: NativeProfileState; error?: string };
type ReadSet = { api: ApiClient; projectId: string; entries: Record<string, ProfileRead> };

/** Each instance settles independently, so an unused unavailable Agent cannot block the selected team. */
export function useInstanceProfiles(api: ApiClient, projectId: string, instances: AgentInstance[], enabled: boolean, onFailure: (error: ApiError) => void) {
  const [reads, setReads] = useState<ReadSet>();
  const [revisions, setRevisions] = useState<Record<string, number>>({});
  const latest = useRef(reads); latest.current = reads;
  const input = useRef(instances); input.current = instances;
  const failure = useRef(onFailure); failure.current = onFailure;
  const keyOf = (instance: AgentInstance) => JSON.stringify([instance.version, instance.availability, revisions[instance.instance_id] ?? 0]);
  const signature = JSON.stringify(instances.map(instance => [instance.instance_id, keyOf(instance)]));

  useEffect(() => {
    if (!enabled) return;
    let live = true;
    const previous = latest.current?.api === api && latest.current.projectId === projectId ? latest.current.entries : {};
    const retained: Record<string, ProfileRead> = {};
    const pending = input.current.filter(instance => {
      const saved = previous[instance.instance_id];
      if (saved?.key !== keyOf(instance)) return true;
      retained[instance.instance_id] = saved;
      return false;
    });
    setReads({ api, projectId, entries: retained });
    for (const instance of pending) {
      const key = keyOf(instance);
      const put = (result: ProfileRead) => {
        if (live) setReads(current => ({ api, projectId, entries: { ...(current?.api === api && current.projectId === projectId ? current.entries : {}), [instance.instance_id]: result } }));
      };
      void api.nativeProfile(projectId, instance.instance_id).then(profile => put({ key, profile })).catch(error => {
        if (!live) return;
        const next = asApiError(error); put({ key, error: next.message });
        if (next.status === 401 || next.status === 403) failure.current(next);
      });
    }
    return () => { live = false; };
  }, [api, projectId, signature, enabled]);

  const profiles: Record<string, NativeProfileState> = {};
  const errors: Record<string, string> = {};
  const pending = new Set<string>();
  for (const instance of instances) {
    const result = reads?.api === api && reads.projectId === projectId ? reads.entries[instance.instance_id] : undefined;
    if (result?.key !== keyOf(instance)) pending.add(instance.instance_id);
    else if (result.profile) profiles[instance.instance_id] = result.profile;
    else if (result.error) errors[instance.instance_id] = result.error;
  }
  function reload(ids: string[] = instances.map(instance => instance.instance_id)) {
    setRevisions(current => {
      const next = { ...current };
      for (const id of ids) next[id] = (next[id] ?? 0) + 1;
      return next;
    });
  }
  return { profiles, errors, pending, reload };
}

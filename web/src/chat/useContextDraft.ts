import { useCallback, useContext, useEffect, useState, useSyncExternalStore, type SetStateAction } from 'react';
import { LabActivityContext } from '../labActivity';

const values = new Map<string, unknown>();
const listeners = new Map<string, Set<() => void>>();

/** Keep an unfinished inspector form with its conversation when navigating away, without locking the chat. */
export function useContextDraft<T>(scope: string, field: string, initial: () => T, retained = true) {
  const [local, setLocal] = useState(initial);
  const key = JSON.stringify([scope, field]);
  if (retained && !values.has(key)) values.set(key, local);
  const subscribe = useCallback((listener: () => void) => {
    if (!retained) return () => undefined;
    const group = listeners.get(key) ?? new Set<() => void>(); listeners.set(key, group); group.add(listener);
    return () => { group.delete(listener); if (!group.size) listeners.delete(key); };
  }, [key, retained]);
  const get = useCallback(() => retained ? values.get(key) as T : local, [key, local, retained]);
  const value = useSyncExternalStore(subscribe, get, get);
  const set = useCallback((change: SetStateAction<T>) => {
    if (!retained) { setLocal(change); return; }
    const current = values.get(key) as T;
    const next = typeof change === 'function' ? (change as (previous: T) => T)(current) : change;
    if (Object.is(next, current)) return;
    values.set(key, next); listeners.get(key)?.forEach(listener => listener());
  }, [key, retained]);
  return [value, set] as const;
}

/** A cached settings draft still needs the close-window warning after switching conversations. */
export function useContextDraftWork(scope: string, field: string, label: string, dirty: boolean, retained: boolean) {
  const update = useContext(LabActivityContext)?.work;
  const key = JSON.stringify(['context-draft', scope, field]);
  useEffect(() => {
    if (!retained) return;
    update?.(key, dirty ? { label, kind: 'draft' } : null);
    // A retained draft outlives navigation, but not an unmounted owner: clear only this key so closing the panel
    // cannot leave the close-window warning stuck forever. A still-mounted dirty owner re-registers on its next setup.
    return () => update?.(key, null);
  }, [key, label, dirty, retained, update]);
}

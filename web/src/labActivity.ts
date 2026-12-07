import { createContext, useContext, useEffect, useId } from 'react';

export type LabWork = { label: string; kind: 'draft' | 'dialog' | 'pending' | 'uncertain' };
export type LabActivity = { active: boolean; serviceEnded?: boolean; endNotice?: { dismiss?: () => void }; openExit: (trigger?: HTMLElement) => void; work: (id: string, value: LabWork | null) => void; reconnect?: (token: string) => void; navigationBlocked?: boolean };
export const LabActivityContext = createContext<LabActivity | null>(null);

export function useLabActivity() { return useContext(LabActivityContext)?.active ?? true; }
export function useLabServiceEnded() { return useContext(LabActivityContext)?.serviceEnded ?? false; }
export function useLabReconnect() { return useContext(LabActivityContext)?.reconnect; }
/** Forms and unresolved commands stay with their owner; an unsent chat draft alone does not block navigation. */
export function useLabNavigationBlocked() { return useContext(LabActivityContext)?.navigationBlocked ?? false; }

// Keep the original form/command as its owner. The exit layer records only the
// reason to return there; it never copies, submits, or discards its state.
export function useLabWork(label: string, kind: LabWork['kind'], present: boolean) {
  const id = useId(); const update = useContext(LabActivityContext)?.work;
  useEffect(() => {
    update?.(id, present ? { label, kind } : null);
    return () => update?.(id, null);
  }, [id, update, label, kind, present]);
}

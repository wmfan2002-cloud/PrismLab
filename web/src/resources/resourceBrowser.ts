import { useSyncExternalStore } from 'react';
import type { ResourceKind } from './types';

export type ResourceSource = 'builtin' | 'local' | 'saved' | 'observed';
type ResourceBrowserView = { kind: ResourceKind; source: ResourceSource; query: string; localSource: string };
type ResourceBrowserState = { view: ResourceBrowserView; offsets: ReadonlyMap<string, number> };
const INITIAL: ResourceBrowserState = { view: { kind: 'skill', source: 'builtin', query: '', localSource: '' }, offsets: new Map() };
// Browsing choices live only in this window, like draft references. No catalog or resource content is retained.
let current = INITIAL;
const listeners = new Set<() => void>();
function subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; }
function publish(next: ResourceBrowserState) { current = next; listeners.forEach(listener => listener()); }

export function resourceBrowserScope(source: ResourceSource, kind: ResourceKind, projectId?: string, conversationId?: string) {
  return JSON.stringify(source === 'observed' ? [source, kind, projectId ?? null, conversationId ?? null] : [source, kind]);
}

/** Re-entering the library restores its view; changing a filter deliberately starts a fresh first page. */
export function useResourceBrowser() {
  const state = useSyncExternalStore(subscribe, () => current, () => INITIAL);
  return {
    view: state.view,
    offset(scope: string) { return state.offsets.get(scope) ?? 0; },
    change(patch: Partial<ResourceBrowserView>) {
      const next = { ...current.view, ...patch };
      if (next.kind === current.view.kind && next.source === current.view.source && next.query === current.view.query && next.localSource === current.view.localSource) return;
      publish({ view: next, offsets: new Map() });
    },
    remember(scope: string, offset: number) {
      if (current.view !== state.view || (current.offsets.get(scope) ?? 0) === offset) return;
      const offsets = new Map(current.offsets); offsets.set(scope, offset); publish({ ...current, offsets });
    },
  };
}

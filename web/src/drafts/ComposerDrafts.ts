import { useCallback } from 'react';
import { createDraftStore, useDraftValues, useDraftWork } from './store';

const store = createDraftStore('composer', '', (value): value is string => typeof value === 'string', value => !value);

export function getComposerDraft(scope: string): string {
  return store.get(scope);
}

export function setComposerDraft(scope: string, value: string, expected?: string): void {
  store.update(scope, current => (expected !== undefined && current !== expected ? current : value));
}

export function updateComposerDraft(scope: string, change: (current: string) => string): void {
  store.update(scope, change);
}

/** Scoped per-conversation draft subscription: typing only re-renders this conversation's subscriber, never App root. */
export function useConversationDraft(scope: string) {
  const value = store.useValue(scope);
  const setValue = useCallback(
    (next: string, expected?: string) => setComposerDraft(scope, next, expected),
    [scope],
  );
  return [value, setValue] as const;
}

export function useComposerDrafts() {
  const values = useDraftValues(store);
  const set = useCallback((change: (current: Record<string, string>) => Record<string, string>) => {
    const current = Object.fromEntries(store.entries().map(entry => [entry.scope, entry.value]));
    const next = change(current);
    for (const key of new Set([...Object.keys(current), ...Object.keys(next)])) {
      store.update(key, () => next[key] ?? '');
    }
  }, []);
  return [values, set] as const;
}

export function ComposerDraftWork() { useDraftWork('composer', '主对话草稿'); return null; }

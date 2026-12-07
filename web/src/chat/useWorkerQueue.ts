import { useCallback, useSyncExternalStore } from 'react';
import { newId } from '../api';

export type WorkerQueuedItem = {
  id: string;
  text: string;
};

type WorkerQueueBucket = {
  items: WorkerQueuedItem[];
  paused: boolean;
};

const EMPTY_BUCKET: WorkerQueueBucket = { items: [], paused: false };
const buckets = new Map<string, WorkerQueueBucket>();
const listeners = new Set<() => void>();

function emit() {
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

function readBucket(key: string): WorkerQueueBucket {
  if (!key) return EMPTY_BUCKET;
  return buckets.get(key) ?? EMPTY_BUCKET;
}

function updateBucket(key: string, change: (current: WorkerQueueBucket) => WorkerQueueBucket) {
  if (!key) return;
  const current = readBucket(key);
  const next = change(current);
  if (next === current) return;
  if (!next.items.length && !next.paused) {
    buckets.delete(key);
  } else {
    buckets.set(key, next);
  }
  emit();
}

/**
 * Per-run pending follow-up queue for an executor thread. Lives in module scope so switching
 * worker tabs or collapsing/reopening the worker pane retains pending messages while the run
 * finishes its current turn.
 */
export function useWorkerQueue(key: string) {
  const bucket = useSyncExternalStore(subscribe, () => readBucket(key), () => EMPTY_BUCKET);

  const add = useCallback((text: string) => {
    const trimmed = text.trim();
    if (!trimmed) return;
    updateBucket(key, current => ({
      ...current,
      items: [...current.items, { id: newId('worker-draft'), text: trimmed }],
    }));
  }, [key]);

  const update = useCallback((id: string, text: string) => {
    const trimmed = text.trim();
    if (!trimmed) return;
    updateBucket(key, current => ({
      ...current,
      items: current.items.map(item => (item.id === id ? { ...item, text: trimmed } : item)),
    }));
  }, [key]);

  const remove = useCallback((id: string) => {
    updateBucket(key, current => {
      const items = current.items.filter(item => item.id !== id);
      return { items, paused: items.length ? current.paused : false };
    });
  }, [key]);

  const setPaused = useCallback((paused: boolean) => {
    updateBucket(key, current => (current.items.length ? { ...current, paused } : EMPTY_BUCKET));
  }, [key]);

  const clear = useCallback(() => {
    updateBucket(key, () => EMPTY_BUCKET);
  }, [key]);

  return {
    items: bucket.items,
    paused: bucket.paused,
    add,
    update,
    remove,
    setPaused,
    clear,
  };
}

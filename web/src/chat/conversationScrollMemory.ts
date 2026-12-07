export type SavedScrollPosition = {
  key: string;
  offset: number;
};

export type ConversationScrollMemory = {
  position: SavedScrollPosition | null;
  following: boolean;
  seen: string;
};

const MAX_ENTRIES = 80;
const store = new Map<string, ConversationScrollMemory>();

/** Bounded 80-entry LRU cache of per-conversation reading positions. */
export function readScrollMemory(key: string): ConversationScrollMemory | undefined {
  const entry = store.get(key);
  if (!entry) return undefined;
  store.delete(key);
  store.set(key, entry);
  return entry;
}

export function writeScrollMemory(key: string, entry: ConversationScrollMemory): void {
  store.delete(key);
  store.set(key, entry);
  while (store.size > MAX_ENTRIES) {
    const oldest = store.keys().next().value;
    if (oldest === undefined) break;
    store.delete(oldest);
  }
}

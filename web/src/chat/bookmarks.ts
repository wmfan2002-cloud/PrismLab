import { useCallback, useEffect, useMemo, useState } from 'react';

export const BOOKMARKS_STORAGE_KEY = 'prismlab:bookmarks:v1';
export const BOOKMARKS_CHANGED_EVENT = 'prismlab:bookmarks-changed';

const MAX_EXCERPT_LENGTH = 240;
const MAX_BOOKMARKS_PER_SCOPE = 200;
const MAX_SCOPES = 200;

export type MessageBookmark = {
  messageId: string;
  excerpt: string;
  role: string;
  createdAt: number;
};

export type MessageBookmarkInput = Omit<MessageBookmark, 'createdAt'> & {
  createdAt?: number;
};

export type ConversationBookmarks = {
  bookmarks: MessageBookmark[];
  bookmarkedIds: ReadonlySet<string>;
  isBookmarked: (messageId: string) => boolean;
  toggle: (item: MessageBookmarkInput) => boolean;
  remove: (messageId: string) => boolean;
};

type BookmarkStore = Record<string, MessageBookmark[]>;

// Fallback store when localStorage is unavailable or throws (e.g. private browsing / quota).
let memoryFallback: BookmarkStore = {};

export function bookmarkScopeKey(projectId: string, conversationId?: string | null): string {
  return `${projectId}:${conversationId || 'default'}`;
}

function normalizeScope(scopeKey: string | null | undefined): string {
  return typeof scopeKey === 'string' ? scopeKey.trim() : '';
}

function normalizeMessageId(messageId: string | null | undefined): string {
  return typeof messageId === 'string' ? messageId.trim() : '';
}

function normalizeExcerpt(excerpt: string): string {
  const compact = excerpt.replace(/\s+/g, ' ').trim();
  if (compact.length <= MAX_EXCERPT_LENGTH) return compact;
  return `${compact.slice(0, MAX_EXCERPT_LENGTH - 1)}…`;
}

function normalizeRole(role: string): string {
  const trimmed = role.trim();
  return trimmed || 'assistant';
}

function parseEntry(raw: unknown): MessageBookmark | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
  const record = raw as Record<string, unknown>;
  const messageId = normalizeMessageId(typeof record.messageId === 'string' ? record.messageId : '');
  if (!messageId) return null;
  const excerpt = typeof record.excerpt === 'string' ? normalizeExcerpt(record.excerpt) : '';
  const role = typeof record.role === 'string' ? normalizeRole(record.role) : 'assistant';
  const createdAt = typeof record.createdAt === 'number' && Number.isFinite(record.createdAt) ? record.createdAt : 0;
  return { messageId, excerpt, role, createdAt };
}

function sanitizeList(raw: unknown): MessageBookmark[] {
  if (!Array.isArray(raw)) return [];
  const seen = new Set<string>();
  const items: MessageBookmark[] = [];
  for (const candidate of raw) {
    const parsed = parseEntry(candidate);
    if (!parsed || seen.has(parsed.messageId)) continue;
    seen.add(parsed.messageId);
    items.push(parsed);
  }
  items.sort((left, right) => left.createdAt - right.createdAt);
  return items.length > MAX_BOOKMARKS_PER_SCOPE ? items.slice(-MAX_BOOKMARKS_PER_SCOPE) : items;
}

function cloneStore(store: BookmarkStore): BookmarkStore {
  const copy: BookmarkStore = {};
  for (const [scope, list] of Object.entries(store)) {
    if (list.length > 0) copy[scope] = list.map(item => ({ ...item }));
  }
  return copy;
}

function readStore(): BookmarkStore {
  if (typeof window === 'undefined') return cloneStore(memoryFallback);
  try {
    const raw = window.localStorage.getItem(BOOKMARKS_STORAGE_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    const store: BookmarkStore = {};
    for (const [scope, list] of Object.entries(parsed as Record<string, unknown>)) {
      const normalizedScope = normalizeScope(scope);
      if (!normalizedScope) continue;
      const sanitized = sanitizeList(list);
      if (sanitized.length > 0) store[normalizedScope] = sanitized;
    }
    return store;
  } catch {
    return cloneStore(memoryFallback);
  }
}

function pruneStore(store: BookmarkStore, maxScopes: number): BookmarkStore {
  const entries = Object.entries(store).filter(([, list]) => list.length > 0);
  if (entries.length <= maxScopes) {
    return Object.fromEntries(entries);
  }
  entries.sort((left, right) => {
    const leftNewest = left[1].reduce((max, item) => Math.max(max, item.createdAt), 0);
    const rightNewest = right[1].reduce((max, item) => Math.max(max, item.createdAt), 0);
    return rightNewest - leftNewest;
  });
  return Object.fromEntries(entries.slice(0, maxScopes));
}

function writeStore(next: BookmarkStore, changedScope: string): void {
  const pruned = pruneStore(next, MAX_SCOPES);
  memoryFallback = cloneStore(pruned);
  if (typeof window !== 'undefined') {
    try {
      if (Object.keys(pruned).length === 0) {
        window.localStorage.removeItem(BOOKMARKS_STORAGE_KEY);
      } else {
        window.localStorage.setItem(BOOKMARKS_STORAGE_KEY, JSON.stringify(pruned));
      }
    } catch {
      try {
        const smaller = pruneStore(pruned, Math.floor(MAX_SCOPES / 2));
        memoryFallback = cloneStore(smaller);
        window.localStorage.setItem(BOOKMARKS_STORAGE_KEY, JSON.stringify(smaller));
      } catch {
        // Keep in-memory fallback for this tab if storage quota is exhausted or blocked.
      }
    }
    window.dispatchEvent(
      new CustomEvent<{ scopeKey: string }>(BOOKMARKS_CHANGED_EVENT, {
        detail: { scopeKey: changedScope },
      }),
    );
  }
}

export function listBookmarks(scopeKey: string | null | undefined): MessageBookmark[] {
  const scope = normalizeScope(scopeKey);
  if (!scope) return [];
  const store = readStore();
  return (store[scope] ?? []).map(item => ({ ...item }));
}

export function isBookmarked(scopeKey: string | null | undefined, messageId: string | null | undefined): boolean {
  const scope = normalizeScope(scopeKey);
  const id = normalizeMessageId(messageId);
  if (!scope || !id) return false;
  const store = readStore();
  const list = store[scope];
  return Array.isArray(list) && list.some(item => item.messageId === id);
}

/** Toggles a message bookmark in the given scope; returns true when added and false when removed. */
export function toggleBookmark(scopeKey: string, item: MessageBookmarkInput): boolean {
  const scope = normalizeScope(scopeKey);
  const messageId = normalizeMessageId(item.messageId);
  if (!scope || !messageId) return false;

  const store = readStore();
  const current = store[scope] ?? [];
  const exists = current.some(entry => entry.messageId === messageId);
  if (exists) {
    const remaining = current.filter(entry => entry.messageId !== messageId);
    if (remaining.length > 0) store[scope] = remaining;
    else delete store[scope];
    writeStore(store, scope);
    return false;
  }

  const nextEntry: MessageBookmark = {
    messageId,
    excerpt: normalizeExcerpt(item.excerpt),
    role: normalizeRole(item.role),
    createdAt: typeof item.createdAt === 'number' && Number.isFinite(item.createdAt) ? item.createdAt : Date.now(),
  };
  const updated = [...current, nextEntry].sort((left, right) => left.createdAt - right.createdAt);
  store[scope] = updated.length > MAX_BOOKMARKS_PER_SCOPE ? updated.slice(-MAX_BOOKMARKS_PER_SCOPE) : updated;
  writeStore(store, scope);
  return true;
}

/** Removes a message bookmark in the given scope; returns true if an entry was removed. */
export function removeBookmark(scopeKey: string, messageId: string): boolean {
  const scope = normalizeScope(scopeKey);
  const id = normalizeMessageId(messageId);
  if (!scope || !id) return false;

  const store = readStore();
  const current = store[scope] ?? [];
  const remaining = current.filter(entry => entry.messageId !== id);
  if (remaining.length === current.length) return false;
  if (remaining.length > 0) store[scope] = remaining;
  else delete store[scope];
  writeStore(store, scope);
  return true;
}

function sameBookmarks(left: readonly MessageBookmark[], right: readonly MessageBookmark[]): boolean {
  if (left.length !== right.length) return false;
  for (let index = 0; index < left.length; index++) {
    const a = left[index];
    const b = right[index];
    if (a.messageId !== b.messageId || a.excerpt !== b.excerpt || a.role !== b.role || a.createdAt !== b.createdAt) {
      return false;
    }
  }
  return true;
}

/** Reactive bookmark subscription synchronized across components (CustomEvent) and browser tabs (storage event). */
export function useConversationBookmarks(scopeKey: string | null | undefined): ConversationBookmarks {
  const scope = normalizeScope(scopeKey);
  const [bookmarks, setBookmarks] = useState<MessageBookmark[]>(() => listBookmarks(scope));

  useEffect(() => {
    const sync = () => {
      const next = listBookmarks(scope);
      setBookmarks(current => (sameBookmarks(current, next) ? current : next));
    };
    sync();
    if (!scope || typeof window === 'undefined') return;

    const onChanged = (event: Event) => {
      const detail = (event as CustomEvent<{ scopeKey?: string }>).detail;
      if (!detail?.scopeKey || detail.scopeKey === scope) sync();
    };
    const onStorage = (event: StorageEvent) => {
      if (event.key === BOOKMARKS_STORAGE_KEY || event.key === null) sync();
    };
    window.addEventListener(BOOKMARKS_CHANGED_EVENT, onChanged);
    window.addEventListener('storage', onStorage);
    return () => {
      window.removeEventListener(BOOKMARKS_CHANGED_EVENT, onChanged);
      window.removeEventListener('storage', onStorage);
    };
  }, [scope]);

  const bookmarkedIds = useMemo(() => new Set(bookmarks.map(item => item.messageId)), [bookmarks]);

  const checkBookmarked = useCallback(
    (messageId: string) => bookmarkedIds.has(normalizeMessageId(messageId)),
    [bookmarkedIds],
  );

  const toggle = useCallback(
    (item: MessageBookmarkInput) => (scope ? toggleBookmark(scope, item) : false),
    [scope],
  );

  const remove = useCallback(
    (messageId: string) => (scope ? removeBookmark(scope, messageId) : false),
    [scope],
  );

  return useMemo(
    () => ({
      bookmarks,
      bookmarkedIds,
      isBookmarked: checkBookmarked,
      toggle,
      remove,
    }),
    [bookmarks, bookmarkedIds, checkBookmarked, toggle, remove],
  );
}

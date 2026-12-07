import { useCallback, useEffect, useMemo, useSyncExternalStore } from 'react';
import { ApiClient, ApiError, asApiError, newId } from '../api';
import { useLabWork } from '../labActivity';
import type { DraftKind, DraftWrite, SavedDraft } from './types';

type Spec = { empty: unknown; valid: (value: unknown) => boolean; isEmpty: (value: unknown) => boolean };
export type DraftEntry = { kind: DraftKind; key: string; value: unknown; saved: unknown; version: string; dirty: boolean; change: number; flight?: DraftWrite; writing?: Promise<void>; error?: ApiError; conflict?: SavedDraft };
export type DraftScope = { id: string; label: string; project: string; conversation: string; api?: ApiClient; enabled: boolean; loaded: boolean; loading: boolean; error?: ApiError; request: number; timer?: number; retryTimer?: number; loadRetries: number; entries: Map<string, DraftEntry> };
const LOAD_RETRY_DELAYS_MS = [1200, 3000] as const;
const MAX_DRAFT_SCOPES = 64;
const specs = new Map<DraftKind, Spec>();
const scopes = new Map<string, DraftScope>();
const scopeRevisions = new Map<string, number>();
const listeners = new Set<() => void>();
const scopeListeners = new Map<string, Set<() => void>>();
const entryListeners = new Map<string, Map<string, Set<() => void>>>();
const kindListeners = new Map<DraftKind, Set<() => void>>();
let revision = 0;
const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
function subscribeScope(id: string, listener: () => void) {
  let set = scopeListeners.get(id);
  if (!set) { set = new Set(); scopeListeners.set(id, set); }
  set.add(listener);
  return () => {
    set!.delete(listener);
    if (set!.size === 0 && scopeListeners.get(id) === set) scopeListeners.delete(id);
  };
}
function subscribeEntry(id: string, kind: DraftKind, key: string, listener: () => void) {
  const eId = entryId(kind, key);
  let byEntry = entryListeners.get(id);
  if (!byEntry) { byEntry = new Map(); entryListeners.set(id, byEntry); }
  let set = byEntry.get(eId);
  if (!set) { set = new Set(); byEntry.set(eId, set); }
  set.add(listener);
  return () => {
    set!.delete(listener);
    if (set!.size === 0 && byEntry!.get(eId) === set) byEntry!.delete(eId);
    if (byEntry!.size === 0 && entryListeners.get(id) === byEntry) entryListeners.delete(id);
  };
}
function subscribeKind(kind: DraftKind, listener: () => void) {
  let set = kindListeners.get(kind);
  if (!set) { set = new Set(); kindListeners.set(kind, set); }
  set.add(listener);
  return () => {
    set!.delete(listener);
    if (set!.size === 0 && kindListeners.get(kind) === set) kindListeners.delete(kind);
  };
}
function changed(scopeId?: string, kind?: DraftKind, key?: string) {
  revision++;
  if (scopeId !== undefined) {
    scopeRevisions.set(scopeId, (scopeRevisions.get(scopeId) ?? 0) + 1);
  }
  listeners.forEach(listener => listener());
  if (scopeId !== undefined) {
    scopeListeners.get(scopeId)?.forEach(listener => listener());
    if (kind !== undefined && key !== undefined) {
      entryListeners.get(scopeId)?.get(entryId(kind, key))?.forEach(listener => listener());
      kindListeners.get(kind)?.forEach(listener => listener());
    } else {
      entryListeners.get(scopeId)?.forEach(set => set.forEach(listener => listener()));
      kindListeners.forEach(set => set.forEach(listener => listener()));
    }
  } else {
    scopeListeners.forEach(set => set.forEach(listener => listener()));
    entryListeners.forEach(byEntry => byEntry.forEach(set => set.forEach(listener => listener())));
    kindListeners.forEach(set => set.forEach(listener => listener()));
  }
}
const entryId = (kind: DraftKind, key: string) => `${kind}\0${key}`;
// Fallback canonical JSON encoding for exotic objects implementing custom `toJSON`.
const encoded = (value: unknown) => JSON.stringify(value, (_key, item: unknown) => {
  if (!item || typeof item !== 'object' || Array.isArray(item)) return item;
  return Object.fromEntries(Object.entries(item).sort(([left], [right]) => left < right ? -1 : left > right ? 1 : 0));
});
function jsonPrimitiveEqual(left: unknown, right: unknown): boolean {
  const normLeft = typeof left === 'number' && !Number.isFinite(left) ? null : left;
  const normRight = typeof right === 'number' && !Number.isFinite(right) ? null : right;
  return normLeft === normRight;
}
/**
 * Fast order-independent structural JSON equality (same semantics as sorted-key JSON.stringify
 * without allocating sorted object copies or serialized strings on every keystroke).
 */
export function sameDraftValue(left: unknown, right: unknown): boolean {
  if (left === right) return true;
  if (left === null || right === null || typeof left !== 'object' || typeof right !== 'object') {
    return jsonPrimitiveEqual(left, right);
  }
  if (
    typeof (left as { toJSON?: unknown }).toJSON === 'function'
    || typeof (right as { toJSON?: unknown }).toJSON === 'function'
  ) {
    return encoded(left) === encoded(right);
  }
  const leftIsArray = Array.isArray(left);
  const rightIsArray = Array.isArray(right);
  if (leftIsArray !== rightIsArray) return false;
  if (leftIsArray) {
    const leftArr = left as unknown[];
    const rightArr = right as unknown[];
    if (leftArr.length !== rightArr.length) return false;
    for (let i = 0; i < leftArr.length; i += 1) {
      const l = leftArr[i] === undefined || typeof leftArr[i] === 'function' || typeof leftArr[i] === 'symbol' ? null : leftArr[i];
      const r = rightArr[i] === undefined || typeof rightArr[i] === 'function' || typeof rightArr[i] === 'symbol' ? null : rightArr[i];
      if (!sameDraftValue(l, r)) return false;
    }
    return true;
  }
  const leftObj = left as Record<string, unknown>;
  const rightObj = right as Record<string, unknown>;
  const leftKeys = Object.keys(leftObj);
  const rightKeys = Object.keys(rightObj);
  let leftDefinedCount = 0;
  for (let i = 0; i < leftKeys.length; i += 1) {
    const k = leftKeys[i];
    const lVal = leftObj[k];
    if (lVal === undefined || typeof lVal === 'function' || typeof lVal === 'symbol') continue;
    leftDefinedCount += 1;
    if (!Object.prototype.hasOwnProperty.call(rightObj, k)) return false;
    const rVal = rightObj[k];
    if (rVal === undefined || typeof rVal === 'function' || typeof rVal === 'symbol') return false;
    if (!sameDraftValue(lVal, rVal)) return false;
  }
  let rightDefinedCount = 0;
  for (let i = 0; i < rightKeys.length; i += 1) {
    const rVal = rightObj[rightKeys[i]];
    if (rVal === undefined || typeof rVal === 'function' || typeof rVal === 'symbol') continue;
    rightDefinedCount += 1;
  }
  return leftDefinedCount === rightDefinedCount;
}
function malformed() { return new ApiError('draft_response_invalid', '已保存草稿的格式无法读取，原内容保留在本机。', 422); }
function notReady() { return new ApiError('draft_not_ready', '请先恢复或核对本机草稿，再发送这条排队内容。', 422); }
function canonical(kind: DraftKind, value: unknown) {
  const spec = specs.get(kind)!;
  return value === null || spec.isEmpty(value) ? spec.empty : value;
}
function differs(kind: DraftKind, left: unknown, right: unknown) { return !sameDraftValue(canonical(kind, left), canonical(kind, right)); }
function refreshDirty(entry: DraftEntry) { entry.dirty = differs(entry.kind, entry.value, entry.saved) || !!entry.flight || !!entry.conflict; }
function olderThanKnown(entry: DraftEntry, version: string) {
  return BigInt(version) < BigInt(entry.version) || !!entry.conflict && BigInt(version) < BigInt(entry.conflict.version);
}

function touchScope(scope: DraftScope) {
  if (scopes.get(scope.id) === scope) {
    scopes.delete(scope.id);
    scopes.set(scope.id, scope);
  }
}
function scopeHasPendingWork(scope: DraftScope): boolean {
  if (scope.loading || scope.timer !== undefined || scope.retryTimer !== undefined) return true;
  for (const entry of scope.entries.values()) {
    if (entry.dirty || entry.flight || entry.writing || entry.conflict || entry.error) return true;
  }
  return false;
}
function evictScope(id: string, scope: DraftScope) {
  clearRetryTimer(scope);
  if (scope.timer !== undefined) {
    globalThis.clearTimeout(scope.timer);
    scope.timer = undefined;
  }
  scopes.delete(id);
  scopeRevisions.delete(id);
}
function evictOldScopes(preserveId: string) {
  if (scopes.size <= MAX_DRAFT_SCOPES) return;
  for (const [id, scope] of scopes) {
    if (scopes.size <= MAX_DRAFT_SCOPES) break;
    if (id === preserveId || scopeListeners.has(id) || entryListeners.has(id) || scopeHasPendingWork(scope)) continue;
    evictScope(id, scope);
  }
  if (scopes.size <= MAX_DRAFT_SCOPES) return;
  for (const [id, scope] of scopes) {
    if (scopes.size <= MAX_DRAFT_SCOPES) break;
    if (id === preserveId || scope.loading) continue;
    let writing = false;
    for (const entry of scope.entries.values()) {
      if (entry.writing) { writing = true; break; }
    }
    if (writing) continue;
    evictScope(id, scope);
  }
}
function scopeFor(id: string): DraftScope {
  let scope = scopes.get(id);
  if (!scope) {
    let identity: unknown; try { identity = JSON.parse(id); } catch { identity = null; }
    const owner: [string, string] = Array.isArray(identity) && identity.length === 2 && typeof identity[0] === 'string' && typeof identity[1] === 'string' ? [identity[0], identity[1]] : ['', ''];
    scope = { id, label: '当前对话', project: owner[0], conversation: owner[1], enabled: false, loaded: false, loading: false, request: 0, loadRetries: 0, entries: new Map() };
    scopes.set(id, scope);
    evictOldScopes(id);
  }
  return scope;
}
function entryFor(scope: DraftScope, kind: DraftKind, key: string) {
  const id = entryId(kind, key); let entry = scope.entries.get(id);
  if (!entry) {
    const empty = specs.get(kind)!.empty;
    entry = { kind, key, value: empty, saved: empty, version: '0', dirty: false, change: 0 };
    scope.entries.set(id, entry);
  }
  return entry;
}
function valueOf(draft: SavedDraft) {
  const spec = specs.get(draft.kind);
  if (!spec || typeof draft.key !== 'string' || typeof draft.version !== 'string' || !/^\d+$/.test(draft.version) || typeof draft.write_id !== 'string' || typeof draft.updated_at_ms !== 'string') throw malformed();
  if (draft.value === null) return spec.empty;
  if (!spec.valid(draft.value)) throw malformed();
  return canonical(draft.kind, draft.value);
}
function checkScope(scope: DraftScope, response: { project_id: string; conversation_id: string }) {
  if (response.project_id !== scope.project || response.conversation_id !== scope.conversation) throw new ApiError('draft_scope_mismatch', '返回的草稿不属于当前对话，已保留当前输入。', 409);
}
function mergeSaved(scope: DraftScope, draft: SavedDraft, changeAtRead: number, initial: boolean) {
  const value = valueOf(draft); const entry = entryFor(scope, draft.kind, draft.key);
  const ownWrite = entry.flight?.write_id === draft.write_id;
  // A read started before a completed write can arrive after it. It can acknowledge an old request, not rewind the draft.
  if (olderThanKnown(entry, draft.version)) {
    if (ownWrite) { entry.flight = undefined; entry.error = undefined; refreshDirty(entry); }
    return;
  }
  const keepLocal = entry.dirty || entry.change !== changeAtRead || initial && entry.change > 0;
  if (ownWrite) entry.flight = undefined;
  if (!ownWrite && keepLocal && differs(entry.kind, entry.value, value) && BigInt(draft.version) > BigInt(entry.version)) {
    entry.conflict = draft; entry.error = undefined; refreshDirty(entry);
    return;
  }
  if (!keepLocal) entry.value = value;
  entry.saved = value; entry.version = draft.version;
  entry.conflict = undefined; entry.error = undefined;
  refreshDirty(entry);
}

function clearRetryTimer(scope: DraftScope) {
  if (scope.retryTimer !== undefined) {
    globalThis.clearTimeout(scope.retryTimer);
    scope.retryTimer = undefined;
  }
}
function isRetryableLoadError(error: ApiError) {
  return error.code !== 'draft_response_invalid'
    && error.code !== 'draft_scope_mismatch'
    && error.status !== 401
    && error.status !== 403;
}
async function load(scope: DraftScope, attempt = 0) {
  if (!scope.api || !scope.enabled || scope.loading) return;
  touchScope(scope);
  clearRetryTimer(scope);
  const changes = new Map([...scope.entries].map(([id, entry]) => [id, entry.change])); const initial = !scope.loaded;
  const request = ++scope.request; scope.loading = true; scope.error = undefined; scope.loadRetries = attempt; changed(scope.id);
  try {
    const response = await scope.api.uiDrafts(scope.project); checkScope(scope, response);
    if (scope.request !== request) return;
    if (!Array.isArray(response.items)) throw malformed();
    response.items.forEach(valueOf);
    for (const draft of response.items) mergeSaved(scope, draft, changes.get(entryId(draft.kind, draft.key)) ?? 0, initial);
    scope.loaded = true;
    scope.loadRetries = 0;
  } catch (error) {
    if (scope.request !== request) return;
    const apiError = asApiError(error);
    if (initial && scope.enabled && isRetryableLoadError(apiError) && attempt < LOAD_RETRY_DELAYS_MS.length && typeof window !== 'undefined') {
      scope.loadRetries = attempt + 1;
      const delay = LOAD_RETRY_DELAYS_MS[attempt];
      scope.retryTimer = window.setTimeout(() => {
        scope.retryTimer = undefined;
        if (scope.request === request && scope.enabled && scope.api && !scope.loaded) void load(scope, attempt + 1);
      }, delay);
    } else {
      scope.error = apiError;
    }
  }
  finally { if (scope.request === request) { scope.loading = false; changed(scope.id); schedule(scope); } }
}

function schedule(scope: DraftScope, immediate = false) {
  if (scope.timer !== undefined) globalThis.clearTimeout(scope.timer);
  scope.timer = undefined;
  if (typeof window === 'undefined' || !scope.enabled || !scope.api || !scope.loaded || scope.loading || scope.error) return;
  let hasDirty = false;
  for (const entry of scope.entries.values()) {
    if (entry.dirty && !entry.writing && !entry.error && !entry.conflict) { hasDirty = true; break; }
  }
  if (!hasDirty) return;
  scope.timer = window.setTimeout(() => { scope.timer = undefined; for (const entry of scope.entries.values()) void save(scope, entry); }, immediate ? 0 : 300);
}
async function save(scope: DraftScope, entry: DraftEntry) {
  if ((!entry.dirty && !entry.flight) || entry.writing || entry.error || entry.conflict || !scope.api || !scope.enabled || !scope.loaded || scope.loading || scope.error) return;
  touchScope(scope);
  const spec = specs.get(entry.kind)!;
  const body = entry.flight ?? { kind: entry.kind, key: entry.key, expected_version: entry.version, write_id: newId('draft-write'), value: spec.isEmpty(entry.value) ? null : entry.value };
  entry.flight = body;
  const operation = (async () => {
    try {
      const response = await scope.api!.saveUiDraft(scope.project, body); checkScope(scope, response);
      if (entry.flight !== body) return;
      if (response.draft.kind !== entry.kind || response.draft.key !== entry.key || response.draft.write_id !== body.write_id || !sameDraftValue(response.draft.value, body.value)) throw malformed();
      const saved = valueOf(response.draft);
      if (olderThanKnown(entry, response.draft.version)) {
        entry.flight = undefined; entry.error = undefined; refreshDirty(entry);
        return;
      }
      entry.version = response.draft.version; entry.saved = saved; entry.flight = undefined;
      entry.error = undefined; entry.conflict = undefined; refreshDirty(entry);
    } catch (error) {
      if (entry.flight !== body) return;
      entry.error = asApiError(error);
      if (entry.error.code === 'draft_version_conflict' || entry.error.code === 'draft_write_conflict') {
        entry.flight = undefined;
        await load(scope);
      }
    } finally { entry.writing = undefined; changed(scope.id, entry.kind, entry.key); schedule(scope); }
  })();
  entry.writing = operation; changed(scope.id, entry.kind, entry.key);
  await operation;
}

/** Existing consumers can use this store without a connection; App binds each actual conversation to private persistence. */
export function createDraftStore<T>(kind: DraftKind, empty: T, valid: (value: unknown) => value is T, isEmpty: (value: T) => boolean) {
  specs.set(kind, { empty, valid, isEmpty: value => isEmpty(value as T) });
  const get = (scope: string, key = 'main') => {
    const existingScope = scopes.get(scope);
    if (!existingScope) return empty;
    const existingEntry = existingScope.entries.get(entryId(kind, key));
    return existingEntry ? (existingEntry.value as T) : empty;
  };
  const update = (id: string, change: (value: T) => T, key = 'main') => {
    const scope = scopeFor(id);
    touchScope(scope);
    const entry = entryFor(scope, kind, key);
    const next = canonical(kind, change(entry.value as T));
    if (next === entry.value || sameDraftValue(next, entry.value)) return;
    entry.value = next; entry.change++; refreshDirty(entry);
    // A changed draft does not replace an uncertain save request or resolve a conflict on its own.
    if (entry.error && !entry.flight && !entry.conflict && entry.error.status < 500) entry.error = undefined;
    changed(scope.id, kind, key); schedule(scope);
  };
  return { get, update,
    entries() { return [...scopes.values()].flatMap(scope => [...scope.entries.values()].filter(entry => entry.kind === kind).map(entry => ({ scope: scope.id, key: entry.key, value: entry.value as T }))); },
    useValue(id: string, key = 'main') {
      const sub = useCallback((listener: () => void) => subscribeEntry(id, kind, key, listener), [id, key]);
      const snapshot = useCallback(() => get(id, key), [id, key]);
      return useSyncExternalStore(sub, snapshot, () => empty);
    },
  };
}

export function useDraftConnection(id: string | undefined, api: ApiClient, enabled: boolean, label: string) {
  useEffect(() => {
    if (!id) return;
    const scope = scopeFor(id);
    touchScope(scope);
    const reconnect = scope.api !== api || !scope.enabled && enabled;
    if (!enabled || reconnect) { clearRetryTimer(scope); scope.loadRetries = 0; }
    if (reconnect && scope.loading) { scope.request++; scope.loading = false; }
    scope.api = api; scope.enabled = enabled; scope.label = label;
    if (enabled && (!scope.loaded || reconnect)) void load(scope, 0); else schedule(scope);
    changed(scope.id);
  }, [id, api, enabled, label]);
}
export function useDraftRevision() { return useSyncExternalStore(subscribe, () => revision, () => 0); }
export function useDraftScope(id: string) {
  const sub = useCallback((listener: () => void) => subscribeScope(id, listener), [id]);
  const snap = useCallback(() => scopeRevisions.get(id) ?? 0, [id]);
  useSyncExternalStore(sub, snap, () => 0);
  return scopeFor(id);
}
function isScopeDraftReady(id: string, kind?: DraftKind, key?: string): boolean {
  const scope = scopes.get(id);
  if (!scope || !scope.api || !scope.enabled || !scope.loaded || scope.loading || scope.error) return false;
  for (const entry of scope.entries.values()) {
    if (entry.conflict && (kind === undefined || entry.kind === kind) && (key === undefined || entry.key === key)) {
      return false;
    }
  }
  return true;
}
export function useDraftReady(id: string, kind?: DraftKind, key?: string) {
  const sub = useCallback((listener: () => void) => subscribeScope(id, listener), [id]);
  const snap = useCallback(() => isScopeDraftReady(id, kind, key), [id, kind, key]);
  return useSyncExternalStore(sub, snap, () => false);
}
function dirtyCountForKind(kind: DraftKind): number {
  let count = 0;
  for (const scope of scopes.values()) {
    for (const entry of scope.entries.values()) {
      if (entry.kind === kind && entry.dirty) count += 1;
    }
  }
  return count;
}
export function useDraftWork(kind: DraftKind, label: string) {
  const sub = useCallback((listener: () => void) => subscribeKind(kind, listener), [kind]);
  const snap = useCallback(() => dirtyCountForKind(kind), [kind]);
  const count = useSyncExternalStore(sub, snap, () => 0);
  useLabWork(`${label}：${count} 份尚未保存到本机`, 'draft', count > 0);
}
export async function retryDrafts(id: string) {
  const scope = scopeFor(id);
  touchScope(scope);
  clearRetryTimer(scope);
  scope.loadRetries = 0;
  if (!scope.loaded || scope.error) { await load(scope, 0); return; }
  const targets: DraftEntry[] = [];
  for (const entry of scope.entries.values()) {
    if (!entry.conflict) {
      entry.error = undefined;
      if (entry.dirty || entry.flight) targets.push(entry);
    }
  }
  changed(scope.id);
  if (targets.length > 0) {
    await Promise.all(targets.map(entry => save(scope, entry)));
  } else {
    schedule(scope, true);
  }
}
/** Before a queued input leaves this window, its exact request is durable and can be replayed by the same ID. */
export async function persistDraft(id: string, kind: DraftKind, key = 'main') {
  const scope = scopeFor(id);
  touchScope(scope);
  const entry = entryFor(scope, kind, key);
  while (true) {
    if (scope.error || entry.error) throw scope.error ?? entry.error;
    if (entry.conflict || !scope.api || !scope.enabled || !scope.loaded || scope.loading) throw notReady();
    if (!entry.dirty && !entry.flight && !entry.writing) return;
    if (entry.writing) await entry.writing; else await save(scope, entry);
  }
}
export function draftHasContent(entry: DraftEntry) { return !specs.get(entry.kind)!.isEmpty(entry.value); }
export function resolveDraft(id: string, entry: DraftEntry, choice: 'saved' | 'local') {
  if (!entry.conflict || entry.writing) return;
  const scope = scopeFor(id); touchScope(scope); const remote = entry.conflict; const saved = valueOf(remote);
  entry.version = remote.version; entry.saved = saved; entry.flight = undefined; entry.conflict = undefined; entry.error = undefined;
  if (choice === 'saved') entry.value = saved;
  entry.change++; refreshDirty(entry); changed(scope.id, entry.kind, entry.key); schedule(scope, true);
}
export function useDraftValues<T>(store: { entries: () => { scope: string; value: T; key: string }[] }) {
  const version = useDraftRevision();
  return useMemo(() => Object.fromEntries(store.entries().filter(entry => entry.key === 'main').map(entry => [entry.scope, entry.value])), [store, version]);
}
export const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === 'object' && !Array.isArray(value);

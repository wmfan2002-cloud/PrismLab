import { useCallback, useSyncExternalStore } from 'react';
import type { OpenFileTab, WorkspaceFileReading, WorkspaceFileTarget, WorkspaceFileView } from './types';

export const MAX_OPEN_FILE_TABS = 8;

type FilesState = { history: WorkspaceFileView[]; readings: Map<string, WorkspaceFileReading>; sequence: number };
const scopes = new Map<string, FilesState>();
const listeners = new Map<string, Set<() => void>>();

function state(scope: string): FilesState {
  let value = scopes.get(scope);
  if (!value) {
    value = { history: [], readings: new Map(), sequence: 0 };
    scopes.set(scope, value);
  }
  return value;
}

function update(scope: string, next: FilesState) {
  scopes.set(scope, next);
  listeners.get(scope)?.forEach(listener => listener());
}

function normalizeTabPath(rawPath: string): string {
  return rawPath.replace(/\\/g, '/').replace(/^\.\//, '').replace(/\/+$/, '');
}

function baseFileName(normalizedPath: string): string {
  const slash = normalizedPath.lastIndexOf('/');
  return slash >= 0 ? normalizedPath.slice(slash + 1) : normalizedPath;
}

// Per-project reactive open-file tab strip store (survives WorkspaceFileDock key remounts).
const tabLists = new Map<string, OpenFileTab[]>();
const tabListeners = new Map<string, Set<() => void>>();
const EMPTY_TABS: OpenFileTab[] = [];

function getTabsSnapshot(projectId: string): OpenFileTab[] {
  return tabLists.get(projectId) ?? EMPTY_TABS;
}

function emitTabs(projectId: string): void {
  tabListeners.get(projectId)?.forEach(listener => listener());
}

export function touchOpenFileTab(projectId: string, target: WorkspaceFileTarget): OpenFileTab[] {
  const normalizedPath = normalizeTabPath(target.path);
  if (!normalizedPath) return getTabsSnapshot(projectId);
  const current = getTabsSnapshot(projectId);
  const entry: OpenFileTab = {
    path: target.path,
    normalizedPath,
    fileName: baseFileName(normalizedPath),
    target: { ...target },
  };
  const existingIndex = current.findIndex(tab => tab.normalizedPath === normalizedPath);
  if (existingIndex >= 0) {
    const existing = current[existingIndex];
    if (
      existing.path === entry.path &&
      existing.target.line === entry.target.line &&
      existing.target.endLine === entry.target.endLine &&
      existing.target.page === entry.target.page
    ) {
      return current;
    }
    const next = current.map((tab, idx) => (idx === existingIndex ? entry : tab));
    tabLists.set(projectId, next);
    emitTabs(projectId);
    return next;
  }
  let next = [...current, entry];
  if (next.length > MAX_OPEN_FILE_TABS) {
    next = next.slice(next.length - MAX_OPEN_FILE_TABS);
  }
  tabLists.set(projectId, next);
  emitTabs(projectId);
  return next;
}

export function removeOpenFileTab(projectId: string, pathOrNormalized: string): {
  tabs: OpenFileTab[];
  fallback: OpenFileTab | null;
} {
  const normalized = normalizeTabPath(pathOrNormalized);
  const current = getTabsSnapshot(projectId);
  const index = current.findIndex(tab => tab.normalizedPath === normalized);
  if (index < 0) return { tabs: current, fallback: current.at(-1) ?? null };
  const next = [...current.slice(0, index), ...current.slice(index + 1)];
  if (next.length === 0) {
    tabLists.delete(projectId);
  } else {
    tabLists.set(projectId, next);
  }
  emitTabs(projectId);
  const fallback = next[Math.min(index, next.length - 1)] ?? null;
  return { tabs: next, fallback };
}

/** Reactive session-scoped list of up to 8 open file tabs for a project's file reader. */
export function useOpenFileTabs(projectId: string) {
  const subscribe = useCallback(
    (listener: () => void) => {
      const set = tabListeners.get(projectId) ?? new Set<() => void>();
      tabListeners.set(projectId, set);
      set.add(listener);
      return () => {
        set.delete(listener);
        if (set.size === 0) tabListeners.delete(projectId);
      };
    },
    [projectId],
  );
  const get = useCallback(() => getTabsSnapshot(projectId), [projectId]);
  const tabs = useSyncExternalStore(subscribe, get, get);
  const touchTab = useCallback(
    (target: WorkspaceFileTarget) => touchOpenFileTab(projectId, target),
    [projectId],
  );
  const closeTab = useCallback(
    (path: string) => removeOpenFileTab(projectId, path),
    [projectId],
  );
  return { tabs, touchTab, closeTab };
}

/** Open file snapshots remain window-local; quoted text is saved with the conversation draft. */
export function useWorkspaceFiles(scope: string) {
  const subscribe = useCallback((listener: () => void) => {
    const all = listeners.get(scope) ?? new Set<() => void>();
    listeners.set(scope, all);
    all.add(listener);
    return () => {
      all.delete(listener);
      if (!all.size) listeners.delete(scope);
    };
  }, [scope]);
  const get = useCallback(() => state(scope), [scope]);
  const value = useSyncExternalStore(subscribe, get, get);
  const open = useCallback((target: WorkspaceFileTarget) => {
    const previous = state(scope);
    const path = target.path.replace(/\\/g, '/');
    let reading = previous.readings.get(path);
    if (!reading) {
      reading = { key: JSON.stringify([scope, path]), positions: {} };
      previous.readings.set(path, reading);
    }
    const id = previous.sequence + 1;
    const next = { id, target: { ...target }, reading };
    const last = previous.history.at(-1);
    const history = last?.reading === reading ? [...previous.history.slice(0, -1), next] : [...previous.history, next];
    update(scope, { ...previous, sequence: id, history });
  }, [scope]);
  const back = useCallback(() => {
    const previous = state(scope);
    update(scope, { ...previous, history: previous.history.slice(0, -1) });
  }, [scope]);
  const close = useCallback(() => {
    const previous = state(scope);
    update(scope, { ...previous, history: [] });
  }, [scope]);
  return { current: value.history.at(-1) ?? null, hasBack: value.history.length > 1, open, back, close };
}

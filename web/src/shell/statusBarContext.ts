import { useSyncExternalStore } from 'react';
import type { Connection } from './Connection';

export type GitStatusFile = {
  path: string;
  staged?: string | null;
  unstaged?: string | null;
  untracked?: boolean;
};

export type GitStatusSnapshot =
  | { is_git_repo: false }
  | {
      is_git_repo: true;
      branch: string | null;
      detached: boolean;
      dirty_count: number;
      staged_count: number;
      untracked_count: number;
      ahead: number;
      behind: number;
      truncated?: boolean;
      files?: GitStatusFile[];
    };

export type KeepAwakeMode = 'off' | 'auto' | 'on';

export type StatusBarMetrics = {
  projectId: string | null;
  projectName: string | null;
  workspacePath: string | null;
  connectionState: Connection;
  activeAgents: number;
  pendingCount: number;
  attentionFailures: number;
  totalTokens: number;
  reportedCostUsd: number;
  gitStatus: GitStatusSnapshot | null;
  keepAwakeMode: KeepAwakeMode;
  keepAwakeAvailable: boolean;
  alwaysOnTop: boolean;
  pinAvailable: boolean;
  uiZoom: number;
};

export const INITIAL_STATUS_BAR_METRICS: StatusBarMetrics = {
  projectId: null,
  projectName: null,
  workspacePath: null,
  connectionState: 'connecting',
  activeAgents: 0,
  pendingCount: 0,
  attentionFailures: 0,
  totalTokens: 0,
  reportedCostUsd: 0,
  gitStatus: null,
  keepAwakeMode: 'off',
  keepAwakeAvailable: false,
  alwaysOnTop: false,
  pinAvailable: false,
  uiZoom: 1,
};

let currentMetrics: StatusBarMetrics = { ...INITIAL_STATUS_BAR_METRICS };
const listeners = new Set<() => void>();

function emit(): void {
  for (const listener of listeners) listener();
}

function gitFilesEqual(
  left: readonly GitStatusFile[] | undefined,
  right: readonly GitStatusFile[] | undefined,
): boolean {
  if (left === right) return true;
  if (!left || !right) return !left?.length && !right?.length;
  if (left.length !== right.length) return false;
  for (let index = 0; index < left.length; index++) {
    const a = left[index];
    const b = right[index];
    if (
      a.path !== b.path ||
      (a.staged ?? null) !== (b.staged ?? null) ||
      (a.unstaged ?? null) !== (b.unstaged ?? null) ||
      Boolean(a.untracked) !== Boolean(b.untracked)
    ) {
      return false;
    }
  }
  return true;
}

function gitStatusEqual(
  left: GitStatusSnapshot | null,
  right: GitStatusSnapshot | null,
): boolean {
  if (left === right) return true;
  if (!left || !right) return false;
  if (left.is_git_repo !== right.is_git_repo) return false;
  if (!left.is_git_repo || !right.is_git_repo) return true;
  return (
    left.branch === right.branch &&
    left.detached === right.detached &&
    left.dirty_count === right.dirty_count &&
    left.staged_count === right.staged_count &&
    left.untracked_count === right.untracked_count &&
    left.ahead === right.ahead &&
    left.behind === right.behind &&
    Boolean(left.truncated) === Boolean(right.truncated) &&
    gitFilesEqual(left.files, right.files)
  );
}

function metricsEqual(left: StatusBarMetrics, right: StatusBarMetrics): boolean {
  return (
    left.projectId === right.projectId &&
    left.projectName === right.projectName &&
    left.workspacePath === right.workspacePath &&
    left.connectionState === right.connectionState &&
    left.activeAgents === right.activeAgents &&
    left.pendingCount === right.pendingCount &&
    left.attentionFailures === right.attentionFailures &&
    left.totalTokens === right.totalTokens &&
    left.reportedCostUsd === right.reportedCostUsd &&
    gitStatusEqual(left.gitStatus, right.gitStatus) &&
    left.keepAwakeMode === right.keepAwakeMode &&
    left.keepAwakeAvailable === right.keepAwakeAvailable &&
    left.alwaysOnTop === right.alwaysOnTop &&
    left.pinAvailable === right.pinAvailable &&
    left.uiZoom === right.uiZoom
  );
}

/** Publish a partial update to the shared bottom status bar store without churning unchanged subscribers. */
export function publishStatusBarMetrics(patch: Partial<StatusBarMetrics>): void {
  const next: StatusBarMetrics = { ...currentMetrics, ...patch };
  if (metricsEqual(currentMetrics, next)) return;
  currentMetrics = next;
  emit();
}

export function getStatusBarMetrics(): StatusBarMetrics {
  return currentMetrics;
}

export function subscribeStatusBarMetrics(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** Subscribe to live chat, workspace, Git, and desktop window metrics for the bottom status bar. */
export function useStatusBarMetrics(): StatusBarMetrics {
  return useSyncExternalStore(
    subscribeStatusBarMetrics,
    getStatusBarMetrics,
    getStatusBarMetrics,
  );
}

import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactElement } from 'react';
import {
  AlertTriangle,
  AtSign,
  BookmarkPlus,
  Check,
  ChevronRight,
  Clock,
  ExternalLink,
  FileDiff,
  GitBranch,
  GitCommitHorizontal,
  History,
  Minus,
  Plus,
  RefreshCw,
  Upload,
  X,
} from 'lucide-react';
import {
  asApiError,
  type GitCommitRequest,
  type GitCommitResponse,
  type GitPushRequest,
  type GitPushResponse,
  type GitStageRequest,
  type GitStageResponse,
} from '../api';
import { Button, EmptyState, IconButton, InlineLoading, Notice, errorDetail, publishToast } from '../ui';
import DiffView from '../chat/transcript/activity/DiffView';
import TimeTravelPanel, {
  type RestorePreview,
  type RestoreReceipt,
  type RestoreRequest,
  type TimeTravelEntry,
} from './TimeTravelPanel';

export type GitChangeStatus = 'M' | 'A' | 'D' | 'R' | 'C' | 'U' | '?' | (string & {});

export interface GitFileChange {
  path: string;
  status?: GitChangeStatus | null;
  staged?: string | boolean | null;
  unstaged?: string | null;
  untracked?: boolean;
  old_path?: string | null;
  additions?: number | null;
  deletions?: number | null;
}

export type WorkspaceGitStatus =
  | { is_git_repo: false }
  | {
      is_git_repo: true;
      branch: string | null;
      head?: string | null;
      upstream?: string | null;
      remote_branch?: string | null;
      detached?: boolean;
      dirty_count?: number;
      staged_count?: number;
      untracked_count?: number;
      ahead?: number;
      behind?: number;
      truncated?: boolean;
      files?: GitFileChange[];
      staged?: GitFileChange[];
      unstaged?: GitFileChange[];
      untracked?: Array<string | GitFileChange>;
    };

export type WorkspaceGitDiffScope = 'working' | 'staged' | 'commit';

export interface WorkspaceGitDiffOptions {
  scope?: WorkspaceGitDiffScope;
  path?: string;
  oid?: string;
  staged?: boolean;
  commit?: string;
  signal?: AbortSignal;
}

export interface WorkspaceGitDiffResult {
  is_git_repo?: boolean;
  scope?: string;
  diff?: string;
  patch?: string;
  text?: string;
  truncated?: boolean;
  binary?: boolean;
  path?: string | null;
  oid?: string | null;
  commit?: string | null;
  files?: GitFileChange[];
  staged?: GitFileChange[];
  unstaged?: GitFileChange[];
  untracked?: Array<string | GitFileChange>;
}

export interface WorkspaceGitCommit {
  oid?: string;
  short_oid?: string;
  sha?: string;
  short_sha?: string;
  subject: string;
  body?: string | null;
  author?: string;
  author_name?: string;
  author_email?: string | null;
  date?: string | null;
  timestamp_ms?: number | null;
  committed_at?: number | string | null;
  refs?: string[];
  files?: Array<string | GitFileChange>;
  additions?: number | null;
  deletions?: number | null;
}

export interface WorkspaceGitLogOptions {
  limit?: number;
  signal?: AbortSignal;
}

export interface WorkspaceGitLogResult {
  is_git_repo?: boolean;
  commits?: WorkspaceGitCommit[];
  items?: WorkspaceGitCommit[];
}

export interface WorkspaceGitApi {
  gitStatus: (projectId: string, signal?: AbortSignal) => Promise<WorkspaceGitStatus>;
  gitDiff: (projectId: string, options?: WorkspaceGitDiffOptions) => Promise<WorkspaceGitDiffResult>;
  gitLog: (
    projectId: string,
    options?: WorkspaceGitLogOptions,
  ) => Promise<WorkspaceGitLogResult | WorkspaceGitCommit[]>;
  projectGitStage?: (
    projectId: string,
    body: GitStageRequest,
  ) => Promise<GitStageResponse>;
  projectGitCommit?: (
    projectId: string,
    body: GitCommitRequest,
  ) => Promise<GitCommitResponse>;
  projectGitPush?: (
    projectId: string,
    body: GitPushRequest,
  ) => Promise<GitPushResponse>;
  listTimeTravel: (
    projectId: string,
    signal?: AbortSignal,
  ) => Promise<{ currentRevision: number; entries: TimeTravelEntry[] }>;
  captureTimeTravelSnapshot: (
    projectId: string,
    body: { label: string; conversationId?: string | null; turnId?: string | null },
  ) => Promise<{ currentRevision: number; entry: TimeTravelEntry }>;
  previewTimeTravelRestore: (
    projectId: string,
    snapshotId: string,
    conversationId?: string | null,
  ) => Promise<RestorePreview>;
  applyTimeTravelRestore: (
    projectId: string,
    request: RestoreRequest,
    conversationId?: string | null,
  ) => Promise<RestoreReceipt>;
}

export interface WorkspaceGitPanelProps {
  projectId: string;
  conversationId?: string;
  api: WorkspaceGitApi;
  connected: boolean;
  onOpenFile?: (path: string) => void;
  onQuoteText?: (text: string) => void;
  onClose?: () => void;
}

type GitSubTab = 'changes' | 'history' | 'snapshots';
type ChangeSectionKey = 'staged' | 'unstaged' | 'untracked';

interface NormalizedChange {
  key: string;
  section: ChangeSectionKey;
  path: string;
  badge: 'M' | 'A' | 'D' | 'R' | 'U';
  oldPath?: string | null;
  additions?: number | null;
  deletions?: number | null;
}

interface DiffLoadState {
  loading: boolean;
  text: string;
  truncated: boolean;
  binary: boolean;
  error: string | null;
  files: GitFileChange[];
}

const INITIAL_LOG_LIMIT = 30;

function normalizeBadge(raw: string, section: ChangeSectionKey): 'M' | 'A' | 'D' | 'R' | 'U' {
  if (section === 'untracked') return 'U';
  const ch = raw.trim().toUpperCase().slice(0, 1);
  if (ch === 'A') return 'A';
  if (ch === 'D') return 'D';
  if (ch === 'R' || ch === 'C') return 'R';
  if (ch === '?' || ch === 'U') return 'U';
  return 'M';
}

function splitPathParts(rawPath: string): { dir: string; base: string } {
  const clean = rawPath.replace(/\\/g, '/').replace(/^\.\//, '');
  const idx = clean.lastIndexOf('/');
  if (idx < 0) return { dir: '', base: clean };
  return { dir: clean.slice(0, idx), base: clean.slice(idx + 1) };
}

function extractDiffText(result: WorkspaceGitDiffResult | null | undefined): string {
  if (!result) return '';
  if (typeof result.diff === 'string') return result.diff;
  if (typeof result.patch === 'string') return result.patch;
  if (typeof result.text === 'string') return result.text;
  return '';
}

function parseFilesFromUnifiedDiff(diffText: string): GitFileChange[] {
  if (!diffText) return [];
  const files: GitFileChange[] = [];
  const seen = new Set<string>();
  const lines = diffText.split('\n');
  let current: GitFileChange | null = null;

  for (const line of lines) {
    const header = /^diff --git a\/(.+?) b\/(.+)$/.exec(line);
    if (header) {
      const path = header[2].trim();
      if (!seen.has(path)) {
        seen.add(path);
        current = { path, status: 'M', additions: 0, deletions: 0 };
        files.push(current);
      } else {
        current = files.find(f => f.path === path) ?? null;
      }
      continue;
    }
    if (!current) continue;
    if (line.startsWith('new file mode ')) {
      current.status = 'A';
    } else if (line.startsWith('deleted file mode ')) {
      current.status = 'D';
    } else if (line.startsWith('rename from ')) {
      current.status = 'R';
      current.old_path = line.slice('rename from '.length).trim();
    } else if (line.startsWith('+') && !line.startsWith('+++ ')) {
      current.additions = (current.additions ?? 0) + 1;
    } else if (line.startsWith('-') && !line.startsWith('--- ')) {
      current.deletions = (current.deletions ?? 0) + 1;
    }
  }
  return files;
}

function normalizeChangeGroups(source: {
  files?: GitFileChange[];
  staged?: GitFileChange[];
  unstaged?: GitFileChange[];
  untracked?: Array<string | GitFileChange>;
} | null): Record<ChangeSectionKey, NormalizedChange[]> {
  const groups: Record<ChangeSectionKey, NormalizedChange[]> = {
    staged: [],
    unstaged: [],
    untracked: [],
  };
  if (!source) return groups;

  const seen = new Set<string>();
  const addItem = (
    section: ChangeSectionKey,
    entry: string | GitFileChange,
    statusOverride?: string | null,
  ) => {
    const path = typeof entry === 'string' ? entry : entry.path;
    if (!path) return;
    const key = `${section}:${path}`;
    if (seen.has(key)) return;
    seen.add(key);
    const rawStatus =
      statusOverride ??
      (typeof entry === 'string' ? 'U' : entry.status || (section === 'untracked' ? 'U' : 'M'));
    groups[section].push({
      key,
      section,
      path,
      badge: normalizeBadge(rawStatus, section),
      oldPath: typeof entry === 'string' ? null : entry.old_path,
      additions: typeof entry === 'string' ? null : entry.additions,
      deletions: typeof entry === 'string' ? null : entry.deletions,
    });
  };

  if (Array.isArray(source.staged)) {
    for (const item of source.staged) addItem('staged', item);
  }
  if (Array.isArray(source.unstaged)) {
    for (const item of source.unstaged) addItem('unstaged', item);
  }
  if (Array.isArray(source.untracked)) {
    for (const item of source.untracked) addItem('untracked', item);
  }
  if (Array.isArray(source.files)) {
    for (const item of source.files) {
      const stagedStr = typeof item.staged === 'string' ? item.staged.trim() : '';
      const unstagedStr = typeof item.unstaged === 'string' ? item.unstaged.trim() : '';

      // Supports backend `GitFileStatus { path, staged: Option<String>, unstaged: Option<String>, untracked: bool }`
      // where a single file may carry both staged and unstaged changes simultaneously.
      if (item.untracked) {
        addItem('untracked', item, 'U');
        continue;
      }
      if (stagedStr || unstagedStr) {
        if (stagedStr) addItem('staged', item, stagedStr);
        if (unstagedStr) addItem('unstaged', item, unstagedStr);
        continue;
      }

      const upper = (item.status || '').trim().toUpperCase();
      const section: ChangeSectionKey =
        upper === '?' || upper === '??' || upper === 'U'
          ? 'untracked'
          : item.staged === true
            ? 'staged'
            : 'unstaged';
      addItem(section, item, upper || undefined);
    }
  }

  return groups;
}

function resolveCommitTimestamp(commit: WorkspaceGitCommit): number | null {
  if (typeof commit.timestamp_ms === 'number' && Number.isFinite(commit.timestamp_ms)) {
    return commit.timestamp_ms;
  }
  if (typeof commit.committed_at === 'number' && Number.isFinite(commit.committed_at)) {
    return commit.committed_at > 1e12 ? commit.committed_at : commit.committed_at * 1000;
  }
  const rawDate = typeof commit.committed_at === 'string' ? commit.committed_at : commit.date;
  if (rawDate) {
    const parsed = Date.parse(rawDate);
    if (Number.isFinite(parsed)) return parsed;
  }
  return null;
}

function formatRelativeTime(timestampMs: number | null): string {
  if (timestampMs === null || !Number.isFinite(timestampMs) || timestampMs <= 0) return '';
  const diffSec = Math.max(0, Math.floor((Date.now() - timestampMs) / 1000));
  if (diffSec < 60) return '刚刚';
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)} 分钟前`;
  if (diffSec < 86400) return `${Math.floor(diffSec / 3600)} 小时前`;
  if (diffSec < 86400 * 30) return `${Math.floor(diffSec / 86400)} 天前`;
  const d = new Date(timestampMs);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
}

function classifyRefKind(ref: string): 'head' | 'tag' | 'remote' | 'branch' {
  const trimmed = ref.trim();
  if (trimmed.startsWith('HEAD') || trimmed.includes('->')) return 'head';
  if (trimmed.startsWith('tag:')) return 'tag';
  if (trimmed.includes('/')) return 'remote';
  return 'branch';
}

function normalizeCommitFiles(raw: Array<string | GitFileChange> | undefined): GitFileChange[] {
  if (!Array.isArray(raw)) return [];
  return raw
    .map(entry =>
      typeof entry === 'string'
        ? { path: entry, status: 'M' as GitChangeStatus }
        : entry,
    )
    .filter(entry => Boolean(entry.path));
}

function formatFileQuote(path: string): string {
  const clean = path.replace(/\\/g, '/');
  return /\s/.test(clean) ? `@"${clean}"` : `@${clean}`;
}

function commitOidOf(commit: WorkspaceGitCommit): string {
  return commit.oid || commit.sha || '';
}

function commitShortShaOf(commit: WorkspaceGitCommit): string {
  const full = commitOidOf(commit);
  return commit.short_oid || commit.short_sha || full.slice(0, 7);
}

function formatCommitQuote(commit: WorkspaceGitCommit): string {
  const sha = commitShortShaOf(commit);
  return `\`${sha}\` ${commit.subject}`;
}

function formatNow(now: Date = new Date()): string {
  const pad2 = (value: number) => (value < 10 ? `0${value}` : String(value));
  return `${now.getFullYear()}-${pad2(now.getMonth() + 1)}-${pad2(now.getDate())} ${pad2(now.getHours())}:${pad2(now.getMinutes())}:${pad2(now.getSeconds())}`;
}

/** Raw failure text for 「详情」; never empty, so an error state always renders. */
function rawError(failure: unknown): string {
  return errorDetail(failure) || asApiError(failure).message;
}

type GitWriteOperation = 'stage' | 'commit' | 'push';
type GitWriteError = { summary: string; detail: string; isConflict: boolean };

const GIT_WRITE_FAILED: Record<GitWriteOperation, string> = {
  stage: '暂存失败，请重试。',
  commit: '提交失败，请重试。',
  push: '推送失败，请重试。',
};

function parseGitWriteError(failure: unknown, operation: GitWriteOperation): GitWriteError {
  const err = asApiError(failure);
  const code = (err.code || '').toLowerCase();
  const isConflict =
    code === 'git_head_changed' ||
    code === 'git_conflict' ||
    (err.status === 409 && code !== 'git_remote_unavailable' && code !== 'git_detached_head');
  const summary =
    code === 'git_conflict'
      ? '仓库有未解决的冲突，请先处理。'
      : code === 'git_detached_head'
        ? '当前不在分支上，无法推送。'
        : code === 'git_remote_unavailable'
          ? '仓库没有配置远端，无法推送。'
          : code === 'git_operation_timeout'
            ? 'Git 操作超时，请刷新后核对结果。'
            : isConflict
              ? 'Git 状态已变化，请刷新后重试。'
              : GIT_WRITE_FAILED[operation];
  return { summary, detail: rawError(failure), isConflict };
}

/**
 * Workspace Git & Non-Git Time Travel Inspector panel for PrismLab's right sidebar / drawer.
 * Displays Staged / Unstaged / Untracked changes with unified DiffView, commit history,
 * and non-Git workspace snapshots with revision-locked preview & restore.
 * Respects AGENTS.md §2.6: Git is strictly optional, with non-Git workspaces landing directly on snapshots.
 * Strict CSP: zero inline styles.
 */
export function WorkspaceGitPanel({
  projectId,
  conversationId,
  api,
  connected,
  onOpenFile,
  onQuoteText,
  onClose,
}: WorkspaceGitPanelProps): ReactElement {
  const [subTab, setSubTab] = useState<GitSubTab>('changes');
  const [status, setStatus] = useState<WorkspaceGitStatus | null>(null);
  const [fallbackChanges, setFallbackChanges] = useState<{
    files?: GitFileChange[];
    staged?: GitFileChange[];
    unstaged?: GitFileChange[];
    untracked?: Array<string | GitFileChange>;
  } | null>(null);
  const [loadingStatus, setLoadingStatus] = useState(false);
  const [statusError, setStatusError] = useState<string | null>(null);

  const [selectedFileKey, setSelectedFileKey] = useState<string | null>(null);
  const [fileDiffs, setFileDiffs] = useState<Record<string, DiffLoadState>>({});

  const [commits, setCommits] = useState<WorkspaceGitCommit[]>([]);
  const [logLoaded, setLogLoaded] = useState(false);
  const [loadingLog, setLoadingLog] = useState(false);
  const [logError, setLogError] = useState<string | null>(null);
  const [logLimit, setLogLimit] = useState(INITIAL_LOG_LIMIT);
  const [expandedCommitSha, setExpandedCommitSha] = useState<string | null>(null);
  const [commitDiffs, setCommitDiffs] = useState<Record<string, DiffLoadState>>({});

  const [timeTravelEntries, setTimeTravelEntries] = useState<TimeTravelEntry[]>([]);
  const [timeTravelLoaded, setTimeTravelLoaded] = useState(false);
  const [loadingTimeTravel, setLoadingTimeTravel] = useState(false);
  const [timeTravelError, setTimeTravelError] = useState<string | null>(null);
  const [snapshotLabel, setSnapshotLabel] = useState('');
  const [capturing, setCapturing] = useState(false);
  const [captureError, setCaptureError] = useState<string | null>(null);

  const [resolvedHead, setResolvedHead] = useState<string | null>(null);
  const [stageBusyPaths, setStageBusyPaths] = useState<Record<string, boolean>>({});
  const [batchStageAction, setBatchStageAction] = useState<'stage' | 'unstage' | null>(null);
  const [commitMessage, setCommitMessage] = useState('');
  const [confirmingCommit, setConfirmingCommit] = useState(false);
  const [committing, setCommitting] = useState(false);
  const [confirmingPush, setConfirmingPush] = useState(false);
  const [pushing, setPushing] = useState(false);
  const [gitWriteError, setGitWriteError] = useState<GitWriteError | null>(null);
  const [gitWriteNotice, setGitWriteNotice] = useState<string | null>(null);

  const [refreshTick, setRefreshTick] = useState(0);
  const [loadedStatusScope, setLoadedStatusScope] = useState<string | null>(null);
  const [loadedLogScope, setLoadedLogScope] = useState<string | null>(null);
  const diffControllersRef = useRef<Map<string, AbortController>>(new Map());
  const timeTravelControllerRef = useRef<AbortController | null>(null);
  const autoSwitchedNonGitRef = useRef(false);
  const lastCommitHeadRef = useRef<{ previous: string | null; committed: string } | null>(null);
  const mountedRef = useRef(true);
  const activeProjectIdRef = useRef(projectId);
  const projectScopeEpochRef = useRef(0);
  const diffGenerationRef = useRef(0);

  if (activeProjectIdRef.current !== projectId) {
    activeProjectIdRef.current = projectId;
    projectScopeEpochRef.current += 1;
  }

  const currentStatusScope = `${projectId}:${refreshTick}`;

  const invalidateDiffs = useCallback(() => {
    diffGenerationRef.current += 1;
    for (const controller of diffControllersRef.current.values()) {
      controller.abort();
    }
    diffControllersRef.current.clear();
    setFileDiffs({});
    setCommitDiffs({});
  }, []);

  // Reset per-project state when switching projects.
  useEffect(() => {
    diffGenerationRef.current += 1;
    for (const controller of diffControllersRef.current.values()) {
      controller.abort();
    }
    diffControllersRef.current.clear();
    timeTravelControllerRef.current?.abort();
    timeTravelControllerRef.current = null;
    autoSwitchedNonGitRef.current = false;
    lastCommitHeadRef.current = null;
    setLoadedStatusScope(null);
    setLoadedLogScope(null);
    setSubTab('changes');
    setStatus(null);
    setFallbackChanges(null);
    setStatusError(null);
    setResolvedHead(null);
    setStageBusyPaths({});
    setBatchStageAction(null);
    setCommitMessage('');
    setConfirmingCommit(false);
    setCommitting(false);
    setConfirmingPush(false);
    setPushing(false);
    setGitWriteError(null);
    setGitWriteNotice(null);
    setSelectedFileKey(null);
    setFileDiffs({});
    setCommits([]);
    setLogLoaded(false);
    setLogError(null);
    setLogLimit(INITIAL_LOG_LIMIT);
    setExpandedCommitSha(null);
    setCommitDiffs({});
    setTimeTravelEntries([]);
    setTimeTravelLoaded(false);
    setLoadingTimeTravel(false);
    setTimeTravelError(null);
    setSnapshotLabel('');
    setCapturing(false);
    setCaptureError(null);
  }, [projectId]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      diffGenerationRef.current += 1;
      for (const controller of diffControllersRef.current.values()) {
        controller.abort();
      }
      diffControllersRef.current.clear();
      timeTravelControllerRef.current?.abort();
      timeTravelControllerRef.current = null;
    };
  }, []);

  // Load workspace git status (and fallback changed file list when status only reports counts).
  useEffect(() => {
    if (!connected) {
      setLoadingStatus(false);
      return;
    }
    const statusScope = `${projectId}:${refreshTick}`;
    const controller = new AbortController();
    let active = true;
    setLoadingStatus(true);
    setStatusError(null);

    void (async () => {
      try {
        const snapshot = await api.gitStatus(projectId, controller.signal);
        if (!active || controller.signal.aborted) return;
        setStatus(snapshot);

        if (snapshot.is_git_repo) {
          if (snapshot.head !== undefined) {
            lastCommitHeadRef.current = null;
            setResolvedHead(snapshot.head ?? null);
          } else if (
            typeof api.projectGitCommit === 'function' ||
            typeof api.projectGitPush === 'function'
          ) {
            try {
              const headResult = await api.gitLog(projectId, {
                limit: 1,
                signal: controller.signal,
              });
              if (!active || controller.signal.aborted) return;
              const list = Array.isArray(headResult)
                ? headResult
                : Array.isArray(headResult.commits)
                  ? headResult.commits
                  : Array.isArray(headResult.items)
                    ? headResult.items
                    : [];
              const logOid = list.length > 0 ? commitOidOf(list[0]) || null : null;
              const pendingCommit = lastCommitHeadRef.current;
              lastCommitHeadRef.current = null;
              if (pendingCommit && logOid === pendingCommit.previous) {
                setResolvedHead(pendingCommit.committed);
              } else {
                setResolvedHead(logOid);
              }
            } catch {
              if (!active || controller.signal.aborted) return;
              lastCommitHeadRef.current = null;
            }
          }

          const hasEmbeddedLists =
            Array.isArray(snapshot.files) ||
            Array.isArray(snapshot.staged) ||
            Array.isArray(snapshot.unstaged) ||
            Array.isArray(snapshot.untracked);
          const hasAnyChanges =
            (snapshot.dirty_count ?? 0) > 0 ||
            (snapshot.staged_count ?? 0) > 0 ||
            (snapshot.untracked_count ?? 0) > 0;

          if (!hasEmbeddedLists && hasAnyChanges) {
            try {
              const summaryDiff = await api.gitDiff(projectId, { signal: controller.signal });
              if (!active || controller.signal.aborted) return;
              const diffFiles =
                summaryDiff.files ??
                (summaryDiff.staged || summaryDiff.unstaged || summaryDiff.untracked
                  ? undefined
                  : parseFilesFromUnifiedDiff(extractDiffText(summaryDiff)));
              setFallbackChanges({
                files: diffFiles,
                staged: summaryDiff.staged,
                unstaged: summaryDiff.unstaged,
                untracked: summaryDiff.untracked,
              });
            } catch {
              if (!active || controller.signal.aborted) return;
              setFallbackChanges(null);
            }
          } else {
            setFallbackChanges(null);
          }
          setLoadedStatusScope(statusScope);
        } else {
          lastCommitHeadRef.current = null;
          setResolvedHead(null);
          setFallbackChanges(null);
          setLoadedStatusScope(statusScope);
          if (!autoSwitchedNonGitRef.current) {
            autoSwitchedNonGitRef.current = true;
            setSubTab('snapshots');
          } else {
            setSubTab(current => (current === 'history' ? 'snapshots' : current));
          }
        }
      } catch (failure) {
        if (!active || controller.signal.aborted) return;
        setStatusError(rawError(failure));
      } finally {
        if (active) setLoadingStatus(false);
      }
    })();

    return () => {
      active = false;
      controller.abort();
    };
  }, [api, projectId, connected, refreshTick]);

  // Load commit history when the History tab is active and workspace is a Git repo.
  useEffect(() => {
    if (!connected || subTab !== 'history' || !status?.is_git_repo) return;
    const logScope = `${projectId}:${refreshTick}`;
    const controller = new AbortController();
    let active = true;
    setLoadingLog(true);
    setLogError(null);

    api
      .gitLog(projectId, { limit: logLimit, signal: controller.signal })
      .then(result => {
        if (!active || controller.signal.aborted) return;
        const list = Array.isArray(result)
          ? result
          : Array.isArray(result.commits)
            ? result.commits
            : Array.isArray(result.items)
              ? result.items
              : [];
        setCommits(list);
        setLogLoaded(true);
        setLoadedLogScope(logScope);
      })
      .catch(failure => {
        if (!active || controller.signal.aborted) return;
        setLogError(rawError(failure));
      })
      .finally(() => {
        if (active) setLoadingLog(false);
      });

    return () => {
      active = false;
      controller.abort();
    };
  }, [api, projectId, connected, subTab, status?.is_git_repo, logLimit, refreshTick]);

  const reloadTimeTravel = useCallback(async () => {
    if (!connected) return;
    timeTravelControllerRef.current?.abort();
    const controller = new AbortController();
    timeTravelControllerRef.current = controller;
    setLoadingTimeTravel(true);
    setTimeTravelError(null);

    try {
      const result = await api.listTimeTravel(projectId, controller.signal);
      if (controller.signal.aborted) return;
      const sorted = [...result.entries].sort((left, right) => right.revision - left.revision);
      setTimeTravelEntries(sorted);
      setTimeTravelLoaded(true);
    } catch (failure) {
      if (controller.signal.aborted) return;
      setTimeTravelError(rawError(failure));
    } finally {
      if (timeTravelControllerRef.current === controller) {
        timeTravelControllerRef.current = null;
        setLoadingTimeTravel(false);
      }
    }
  }, [api, connected, projectId]);

  // Lazy-load Time Travel snapshots when the Snapshots tab is active or refreshed.
  useEffect(() => {
    if (!connected || subTab !== 'snapshots') return;
    void reloadTimeTravel();
    return () => {
      timeTravelControllerRef.current?.abort();
      timeTravelControllerRef.current = null;
    };
  }, [connected, subTab, reloadTimeTravel, refreshTick]);

  const changeGroups = useMemo(() => {
    if (!status || !status.is_git_repo) {
      return { staged: [], unstaged: [], untracked: [] } as Record<ChangeSectionKey, NormalizedChange[]>;
    }
    const hasEmbedded =
      Array.isArray(status.files) ||
      Array.isArray(status.staged) ||
      Array.isArray(status.unstaged) ||
      Array.isArray(status.untracked);
    return normalizeChangeGroups(hasEmbedded ? status : fallbackChanges);
  }, [status, fallbackChanges]);

  const allChanges = useMemo(
    () => [...changeGroups.staged, ...changeGroups.unstaged, ...changeGroups.untracked],
    [changeGroups],
  );

  const selectedChange = useMemo(
    () => allChanges.find(item => item.key === selectedFileKey) ?? null,
    [allChanges, selectedFileKey],
  );

  const totalChangeCount = useMemo(() => {
    if (!status || !status.is_git_repo) return 0;
    return Math.max(allChanges.length, status.dirty_count ?? 0);
  }, [status, allChanges.length]);

  const stageablePaths = useMemo(() => {
    const seen = new Set<string>();
    const paths: string[] = [];
    for (const item of changeGroups.unstaged) {
      if (!seen.has(item.path)) {
        seen.add(item.path);
        paths.push(item.path);
      }
    }
    for (const item of changeGroups.untracked) {
      if (!seen.has(item.path)) {
        seen.add(item.path);
        paths.push(item.path);
      }
    }
    return paths;
  }, [changeGroups.unstaged, changeGroups.untracked]);

  const unstageablePaths = useMemo(() => {
    const seen = new Set<string>();
    const paths: string[] = [];
    for (const item of changeGroups.staged) {
      if (!seen.has(item.path)) {
        seen.add(item.path);
        paths.push(item.path);
      }
    }
    return paths;
  }, [changeGroups.staged]);

  const loadFileDiff = useCallback(
    (change: NormalizedChange) => {
      if (!connected) return;
      const key = change.key;
      const existingController = diffControllersRef.current.get(key);
      existingController?.abort();

      const requestProjectId = projectId;
      const requestEpoch = projectScopeEpochRef.current;
      const requestGeneration = diffGenerationRef.current;
      const controller = new AbortController();
      diffControllersRef.current.set(key, controller);
      setFileDiffs(prev => ({
        ...prev,
        [key]: {
          loading: true,
          text: prev[key]?.text ?? '',
          truncated: false,
          binary: false,
          error: null,
          files: prev[key]?.files ?? [],
        },
      }));

      api
        .gitDiff(requestProjectId, {
          scope: change.section === 'staged' ? 'staged' : 'working',
          path: change.path,
          staged: change.section === 'staged',
          signal: controller.signal,
        })
        .then(result => {
          if (
            !mountedRef.current ||
            controller.signal.aborted ||
            activeProjectIdRef.current !== requestProjectId ||
            projectScopeEpochRef.current !== requestEpoch ||
            diffGenerationRef.current !== requestGeneration
          ) {
            return;
          }
          const text = extractDiffText(result);
          setFileDiffs(prev => ({
            ...prev,
            [key]: {
              loading: false,
              text,
              truncated: Boolean(result.truncated),
              binary: Boolean(result.binary),
              error: null,
              files: Array.isArray(result.files) ? result.files : [],
            },
          }));
        })
        .catch(failure => {
          if (
            !mountedRef.current ||
            controller.signal.aborted ||
            activeProjectIdRef.current !== requestProjectId ||
            projectScopeEpochRef.current !== requestEpoch ||
            diffGenerationRef.current !== requestGeneration
          ) {
            return;
          }
          setFileDiffs(prev => ({
            ...prev,
            [key]: {
              loading: false,
              text: '',
              truncated: false,
              binary: false,
              error: rawError(failure),
              files: [],
            },
          }));
        })
        .finally(() => {
          if (diffControllersRef.current.get(key) === controller) {
            diffControllersRef.current.delete(key);
          }
        });
    },
    [api, connected, projectId],
  );

  const loadCommitDiff = useCallback(
    (commit: WorkspaceGitCommit) => {
      const oid = commitOidOf(commit);
      if (!connected || !oid) return;
      const key = `commit:${oid}`;
      const existingController = diffControllersRef.current.get(key);
      existingController?.abort();

      const requestProjectId = projectId;
      const requestEpoch = projectScopeEpochRef.current;
      const requestGeneration = diffGenerationRef.current;
      const controller = new AbortController();
      diffControllersRef.current.set(key, controller);
      setCommitDiffs(prev => ({
        ...prev,
        [oid]: {
          loading: true,
          text: prev[oid]?.text ?? '',
          truncated: false,
          binary: false,
          error: null,
          files: prev[oid]?.files ?? normalizeCommitFiles(commit.files),
        },
      }));

      api
        .gitDiff(requestProjectId, { scope: 'commit', oid, commit: oid, signal: controller.signal })
        .then(result => {
          if (
            !mountedRef.current ||
            controller.signal.aborted ||
            activeProjectIdRef.current !== requestProjectId ||
            projectScopeEpochRef.current !== requestEpoch ||
            diffGenerationRef.current !== requestGeneration
          ) {
            return;
          }
          const text = extractDiffText(result);
          const embeddedFiles =
            Array.isArray(result.files) && result.files.length > 0
              ? result.files
              : normalizeCommitFiles(commit.files);
          const files = embeddedFiles.length > 0 ? embeddedFiles : parseFilesFromUnifiedDiff(text);
          setCommitDiffs(prev => ({
            ...prev,
            [oid]: {
              loading: false,
              text,
              truncated: Boolean(result.truncated),
              binary: Boolean(result.binary),
              error: null,
              files,
            },
          }));
        })
        .catch(failure => {
          if (
            !mountedRef.current ||
            controller.signal.aborted ||
            activeProjectIdRef.current !== requestProjectId ||
            projectScopeEpochRef.current !== requestEpoch ||
            diffGenerationRef.current !== requestGeneration
          ) {
            return;
          }
          setCommitDiffs(prev => ({
            ...prev,
            [oid]: {
              loading: false,
              text: '',
              truncated: false,
              binary: false,
              error: rawError(failure),
              files: normalizeCommitFiles(commit.files),
            },
          }));
        })
        .finally(() => {
          if (diffControllersRef.current.get(key) === controller) {
            diffControllersRef.current.delete(key);
          }
        });
    },
    [api, connected, projectId],
  );

  // Re-fetch the selected file diff automatically when diffs were invalidated (refresh / stage / commit)
  // and the selected entry remains valid after the refreshed status settles.
  useEffect(() => {
    if (!connected || subTab !== 'changes') return;
    if (loadedStatusScope !== currentStatusScope) return;
    if (!selectedChange) return;
    if (fileDiffs[selectedChange.key] !== undefined) return;
    loadFileDiff(selectedChange);
  }, [connected, subTab, loadedStatusScope, currentStatusScope, selectedChange, fileDiffs, loadFileDiff]);

  const expandedCommit = useMemo(
    () => (expandedCommitSha ? commits.find(item => commitOidOf(item) === expandedCommitSha) ?? null : null),
    [commits, expandedCommitSha],
  );

  useEffect(() => {
    if (!connected || subTab !== 'history') return;
    if (loadedLogScope !== currentStatusScope) return;
    if (!expandedCommit || !expandedCommitSha) return;
    if (commitDiffs[expandedCommitSha] !== undefined) return;
    loadCommitDiff(expandedCommit);
  }, [connected, subTab, loadedLogScope, currentStatusScope, expandedCommit, expandedCommitSha, commitDiffs, loadCommitDiff]);

  function handleSelectChange(change: NormalizedChange) {
    if (selectedFileKey === change.key) {
      setSelectedFileKey(null);
      return;
    }
    setSelectedFileKey(change.key);
    loadFileDiff(change);
  }

  function handleToggleCommit(commit: WorkspaceGitCommit) {
    const oid = commitOidOf(commit);
    if (!oid) return;
    if (expandedCommitSha === oid) {
      setExpandedCommitSha(null);
      return;
    }
    setExpandedCommitSha(oid);
    if (!commitDiffs[oid] || commitDiffs[oid].error) {
      loadCommitDiff(commit);
    }
  }

  function handleQuote(text: string, label: string) {
    if (!onQuoteText) return;
    onQuoteText(text);
    publishToast({ message: `已引用 ${label}`, tone: 'success', durationMs: 2000 });
  }

  function handleRefresh() {
    lastCommitHeadRef.current = null;
    invalidateDiffs();
    setRefreshTick(tick => tick + 1);
  }

  function handleRefreshAfterGitWriteError() {
    setGitWriteError(null);
    setConfirmingCommit(false);
    setConfirmingPush(false);
    handleRefresh();
  }

  const canStage = typeof api.projectGitStage === 'function';
  const canCommit = typeof api.projectGitCommit === 'function';
  const canPush = typeof api.projectGitPush === 'function';
  const gitWriteBusy =
    Object.values(stageBusyPaths).some(Boolean) ||
    batchStageAction !== null ||
    committing ||
    pushing;

  async function handleStageAction(
    action: 'stage' | 'unstage',
    paths: string[],
    singlePath?: string,
  ) {
    const stageFn = api.projectGitStage;
    const uniquePaths = Array.from(new Set(paths.map(path => path.trim()).filter(Boolean)));
    if (!connected || !stageFn || uniquePaths.length === 0 || gitWriteBusy) return;

    const requestProjectId = projectId;
    const requestEpoch = projectScopeEpochRef.current;
    const isCurrentScope = () =>
      mountedRef.current &&
      activeProjectIdRef.current === requestProjectId &&
      projectScopeEpochRef.current === requestEpoch;

    setGitWriteError(null);
    setGitWriteNotice(null);
    setConfirmingCommit(false);
    setConfirmingPush(false);
    if (singlePath) {
      setStageBusyPaths(prev => ({ ...prev, [singlePath]: true }));
    } else {
      setBatchStageAction(action);
    }

    try {
      await stageFn(requestProjectId, { action, paths: uniquePaths });
      if (!isCurrentScope()) return;
      invalidateDiffs();
      setRefreshTick(tick => tick + 1);
    } catch (failure) {
      if (!isCurrentScope()) return;
      setGitWriteError(parseGitWriteError(failure, 'stage'));
    } finally {
      if (!isCurrentScope()) return;
      if (singlePath) {
        setStageBusyPaths(prev => {
          const next = { ...prev };
          delete next[singlePath];
          return next;
        });
      } else {
        setBatchStageAction(null);
      }
    }
  }

  function handleOpenCommitConfirm() {
    if (!connected || !canCommit || gitWriteBusy || stagedCount === 0 || !commitMessage.trim()) return;
    setGitWriteError(null);
    setGitWriteNotice(null);
    setConfirmingPush(false);
    setConfirmingCommit(true);
  }

  async function handleConfirmCommit() {
    const commitFn = api.projectGitCommit;
    const trimmed = commitMessage.trim();
    if (!connected || !commitFn || committing || gitWriteBusy || stagedCount === 0 || !trimmed) {
      return;
    }

    const requestProjectId = projectId;
    const requestEpoch = projectScopeEpochRef.current;
    const isCurrentScope = () =>
      mountedRef.current &&
      activeProjectIdRef.current === requestProjectId &&
      projectScopeEpochRef.current === requestEpoch;

    setCommitting(true);
    setGitWriteError(null);
    setGitWriteNotice(null);

    try {
      const receipt = await commitFn(requestProjectId, {
        message: trimmed,
        expected_head: resolvedHead ?? null,
        confirm: true,
      });
      if (!isCurrentScope()) return;
      lastCommitHeadRef.current = { previous: resolvedHead, committed: receipt.head };
      setResolvedHead(receipt.head);
      setCommitMessage('');
      setConfirmingCommit(false);
      invalidateDiffs();
      setLogLoaded(false);
      const shortSha = receipt.head.slice(0, 7);
      setGitWriteNotice(`已创建提交 ${shortSha} · ${receipt.summary}`);
      publishToast({ message: `已提交 ${shortSha}`, tone: 'success', durationMs: 2500 });
      setRefreshTick(tick => tick + 1);
    } catch (failure) {
      if (!isCurrentScope()) return;
      const parsed = parseGitWriteError(failure, 'commit');
      setGitWriteError(parsed);
      if (parsed.isConflict) setConfirmingCommit(false);
    } finally {
      if (!isCurrentScope()) return;
      setCommitting(false);
    }
  }

  function handleOpenPushConfirm() {
    if (!canPush || pushDisabled) return;
    setGitWriteError(null);
    setGitWriteNotice(null);
    setConfirmingCommit(false);
    setConfirmingPush(true);
  }

  async function handleConfirmPush() {
    const pushFn = api.projectGitPush;
    if (
      !connected ||
      !pushFn ||
      !resolvedHead ||
      pushing ||
      gitWriteBusy ||
      status?.is_git_repo !== true ||
      status.detached
    ) {
      return;
    }

    const requestProjectId = projectId;
    const requestEpoch = projectScopeEpochRef.current;
    const isCurrentScope = () =>
      mountedRef.current &&
      activeProjectIdRef.current === requestProjectId &&
      projectScopeEpochRef.current === requestEpoch;

    setPushing(true);
    setGitWriteError(null);
    setGitWriteNotice(null);

    try {
      const receipt = await pushFn(requestProjectId, {
        expected_head: resolvedHead,
        confirm: true,
      });
      if (!isCurrentScope()) return;
      setConfirmingPush(false);
      const shortSha = receipt.head.slice(0, 7);
      setGitWriteNotice(`已推送到 ${receipt.remote}/${receipt.branch}（${shortSha}）`);
      publishToast({
        message: `已推送到 ${receipt.remote}/${receipt.branch}`,
        tone: 'success',
        durationMs: 2500,
      });
      setRefreshTick(tick => tick + 1);
    } catch (failure) {
      if (!isCurrentScope()) return;
      const parsed = parseGitWriteError(failure, 'push');
      setGitWriteError(parsed);
      if (parsed.isConflict) setConfirmingPush(false);
    } finally {
      if (!isCurrentScope()) return;
      setPushing(false);
    }
  }

  async function handleCaptureSnapshot() {
    if (!connected || capturing) return;
    const trimmed = snapshotLabel.trim();
    const label = trimmed || `手动快照 ${formatNow()}`;
    const requestProjectId = projectId;
    const requestEpoch = projectScopeEpochRef.current;
    const isCurrentScope = () =>
      mountedRef.current &&
      activeProjectIdRef.current === requestProjectId &&
      projectScopeEpochRef.current === requestEpoch;

    setCapturing(true);
    setCaptureError(null);
    try {
      const result = await api.captureTimeTravelSnapshot(requestProjectId, {
        label,
        conversationId,
      });
      if (!isCurrentScope()) return;
      setSnapshotLabel('');
      publishToast({
        message: `已创建快照 r${result.entry.revision} · ${result.entry.label}`,
        tone: 'success',
        durationMs: 2500,
      });
      await reloadTimeTravel();
    } catch (failure) {
      if (!isCurrentScope()) return;
      setCaptureError(rawError(failure));
    } finally {
      if (!isCurrentScope()) return;
      setCapturing(false);
    }
  }

  const isRepo = status?.is_git_repo === true;
  const branchLabel = isRepo
    ? status.branch || (status.detached ? 'HEAD（分离）' : 'HEAD')
    : status
      ? '非 Git 工作区'
      : '工作区';

  const visibleTabs: readonly GitSubTab[] = isRepo
    ? ['changes', 'history', 'snapshots']
    : ['snapshots', 'changes'];

  function handleTabKeyDown(event: KeyboardEvent<HTMLButtonElement>, current: GitSubTab) {
    const idx = visibleTabs.indexOf(current);
    if (idx < 0) return;
    let nextIdx: number | null = null;
    if (event.key === 'ArrowRight') nextIdx = (idx + 1) % visibleTabs.length;
    else if (event.key === 'ArrowLeft') nextIdx = (idx - 1 + visibleTabs.length) % visibleTabs.length;
    else if (event.key === 'Home') nextIdx = 0;
    else if (event.key === 'End') nextIdx = visibleTabs.length - 1;
    if (nextIdx === null) return;
    event.preventDefault();
    setSubTab(visibleTabs[nextIdx]);
  }

  const stagedCount =
    allChanges.length > 0
      ? changeGroups.staged.length
      : (isRepo ? (status.staged_count ?? 0) : 0);
  const aheadCount = isRepo ? (status.ahead ?? 0) : 0;
  const behindCount = isRepo ? (status.behind ?? 0) : 0;
  const hasRemoteTracking = isRepo && Boolean(status.upstream || status.remote_branch);
  const hasPushableTarget = aheadCount > 0 || hasRemoteTracking;
  const pushDisabled =
    !connected ||
    gitWriteBusy ||
    !resolvedHead ||
    (isRepo && Boolean(status.detached)) ||
    !hasPushableTarget;
  const pushStatusHint = !isRepo
    ? ''
    : status.detached
      ? '分离 HEAD，无法推送'
      : !resolvedHead
        ? '还没有提交，无法推送'
        : aheadCount > 0 && behindCount > 0
          ? `领先 ${aheadCount} · 落后 ${behindCount}`
          : aheadCount > 0
            ? `领先 ${aheadCount}${status.upstream ? ` · ${status.upstream}` : ''}`
            : hasRemoteTracking
              ? `跟踪 ${status.upstream || status.remote_branch}`
              : '没有可推送的提交';

  const sections: ReadonlyArray<{ key: ChangeSectionKey; title: string; items: NormalizedChange[] }> = [
    { key: 'staged', title: '已暂存', items: changeGroups.staged },
    { key: 'unstaged', title: '未暂存', items: changeGroups.unstaged },
    { key: 'untracked', title: '未跟踪', items: changeGroups.untracked },
  ];

  const activeDiffState = selectedChange ? fileDiffs[selectedChange.key] : undefined;

  return (
    <section className="wgit-root" data-repo-kind={status ? (isRepo ? 'git' : 'timetravel') : undefined} aria-label="变更与快照">
      <header className="wgit-header">
        <div className="wgit-branch-wrap" title={isRepo ? branchLabel : undefined}>
          {isRepo ? (
            <GitBranch size={14} strokeWidth={1.75} className="wgit-branch-icon" aria-hidden="true" />
          ) : (
            <History size={14} strokeWidth={1.75} className="wgit-branch-icon wgit-branch-icon--timetravel" aria-hidden="true" />
          )}
          <span className="wgit-branch-name">{branchLabel}</span>
          {isRepo && ((status.ahead ?? 0) > 0 || (status.behind ?? 0) > 0) && (
            <span className="wgit-sync-pill" aria-label={`领先 ${status.ahead ?? 0}，落后 ${status.behind ?? 0}`}>
              {(status.ahead ?? 0) > 0 ? `↑${status.ahead}` : ''}
              {(status.ahead ?? 0) > 0 && (status.behind ?? 0) > 0 ? ' ' : ''}
              {(status.behind ?? 0) > 0 ? `↓${status.behind}` : ''}
            </span>
          )}
        </div>

        <div className="wgit-header-actions">
          <IconButton
            size="sm"
            label="刷新"
            icon={<RefreshCw size={16} strokeWidth={1.75} />}
            disabled={!connected || loadingStatus || loadingLog || loadingTimeTravel}
            busy={loadingStatus || loadingLog || loadingTimeTravel}
            onClick={handleRefresh}
          />
          {onClose && (
            <IconButton
              size="sm"
              label="关闭"
              icon={<X size={16} strokeWidth={1.75} />}
              onClick={onClose}
            />
          )}
        </div>
      </header>

      {status && (
        <div className="wgit-tabs" role="tablist" aria-label="视图">
          {isRepo ? (
            <>
              <button
                type="button"
                role="tab"
                className="wgit-tab"
                aria-selected={subTab === 'changes'}
                data-active={subTab === 'changes' ? 'true' : undefined}
                onClick={() => setSubTab('changes')}
                onKeyDown={event => handleTabKeyDown(event, 'changes')}
              >
                <FileDiff size={14} strokeWidth={1.75} aria-hidden="true" />
                <span>变更</span>
                {totalChangeCount > 0 && <span className="wgit-tab-count">{totalChangeCount}</span>}
              </button>
              <button
                type="button"
                role="tab"
                className="wgit-tab"
                aria-selected={subTab === 'history'}
                data-active={subTab === 'history' ? 'true' : undefined}
                onClick={() => setSubTab('history')}
                onKeyDown={event => handleTabKeyDown(event, 'history')}
              >
                <History size={14} strokeWidth={1.75} aria-hidden="true" />
                <span>提交历史</span>
                {logLoaded && commits.length > 0 && <span className="wgit-tab-count">{commits.length}</span>}
              </button>
              <button
                type="button"
                role="tab"
                className="wgit-tab"
                aria-selected={subTab === 'snapshots'}
                data-active={subTab === 'snapshots' ? 'true' : undefined}
                onClick={() => setSubTab('snapshots')}
                onKeyDown={event => handleTabKeyDown(event, 'snapshots')}
              >
                <Clock size={14} strokeWidth={1.75} aria-hidden="true" />
                <span>快照</span>
                {timeTravelLoaded && timeTravelEntries.length > 0 && (
                  <span className="wgit-tab-count">{timeTravelEntries.length}</span>
                )}
              </button>
            </>
          ) : (
            <>
              <button
                type="button"
                role="tab"
                className="wgit-tab"
                aria-selected={subTab === 'snapshots'}
                data-active={subTab === 'snapshots' ? 'true' : undefined}
                onClick={() => setSubTab('snapshots')}
                onKeyDown={event => handleTabKeyDown(event, 'snapshots')}
              >
                <Clock size={14} strokeWidth={1.75} aria-hidden="true" />
                <span>快照</span>
                {timeTravelLoaded && timeTravelEntries.length > 0 && (
                  <span className="wgit-tab-count">{timeTravelEntries.length}</span>
                )}
              </button>
              <button
                type="button"
                role="tab"
                className="wgit-tab"
                aria-selected={subTab === 'changes'}
                data-active={subTab === 'changes' ? 'true' : undefined}
                onClick={() => setSubTab('changes')}
                onKeyDown={event => handleTabKeyDown(event, 'changes')}
              >
                <GitBranch size={14} strokeWidth={1.75} aria-hidden="true" />
                <span>Git 状态</span>
              </button>
            </>
          )}
        </div>
      )}

      <div className="wgit-body">
        {!connected && (
          <Notice compact tone="warning">
            连接已中断，恢复后自动刷新。
          </Notice>
        )}

        {statusError && (
          <Notice
            compact
            tone="error"
            role="alert"
            detail={statusError}
            action={
              <Button size="sm" variant="quiet" disabled={!connected || loadingStatus} onClick={handleRefresh}>
                重试
              </Button>
            }
          >
            工作区状态没有载入，请重试。
          </Notice>
        )}

        {loadingStatus && !status ? (
          <InlineLoading>正在读取工作区状态…</InlineLoading>
        ) : status && subTab === 'snapshots' ? (
          <div className="wgit-snapshots-view">
            <form
              className="wgit-snapshot-bar"
              onSubmit={event => {
                event.preventDefault();
                void handleCaptureSnapshot();
              }}
            >
              <input
                type="text"
                className="wgit-snapshot-input"
                value={snapshotLabel}
                onChange={event => {
                  setSnapshotLabel(event.target.value);
                  if (captureError) setCaptureError(null);
                }}
                placeholder="快照备注（可选）"
                aria-label="快照备注"
                maxLength={200}
                disabled={!connected || capturing}
              />
              <Button
                type="submit"
                size="sm"
                variant="secondary"
                className="wgit-snapshot-submit"
                icon={<BookmarkPlus size={14} strokeWidth={1.75} aria-hidden="true" />}
                disabled={!connected || capturing}
                busy={capturing}
              >
                {capturing ? '创建中…' : '创建快照'}
              </Button>
            </form>

            {captureError && (
              <Notice compact tone="error" role="alert" detail={captureError}>
                创建快照失败，请重试。
              </Notice>
            )}

            {timeTravelError && (
              <Notice
                compact
                tone="error"
                role="alert"
                detail={timeTravelError}
                action={
                  <Button
                    size="sm"
                    variant="quiet"
                    disabled={!connected || loadingTimeTravel}
                    onClick={() => void reloadTimeTravel()}
                  >
                    重试
                  </Button>
                }
              >
                快照没有载入，请重试。
              </Notice>
            )}

            {loadingTimeTravel && !timeTravelLoaded ? (
              <InlineLoading>正在读取快照…</InlineLoading>
            ) : (
              <TimeTravelPanel
                entries={timeTravelEntries}
                onPreviewRestore={id => api.previewTimeTravelRestore(projectId, id, conversationId)}
                onApplyRestore={async req => {
                  const receipt = await api.applyTimeTravelRestore(projectId, req, conversationId);
                  await reloadTimeTravel();
                  if (isRepo) handleRefresh();
                  return receipt;
                }}
              />
            )}
          </div>
        ) : status && !status.is_git_repo ? (
          <EmptyState
            compact
            icon={<GitBranch size={24} strokeWidth={1.75} />}
            title="工作区不是 Git 仓库"
            action={
              <Button size="sm" variant="quiet" onClick={() => setSubTab('snapshots')}>
                查看快照
              </Button>
            }
          />
        ) : isRepo && subTab === 'changes' ? (
          <div className="wgit-changes-view">
            {gitWriteError && (
              <Notice
                compact
                tone="error"
                role="alert"
                detail={gitWriteError.detail}
                action={
                  <>
                    {gitWriteError.isConflict && (
                      <Button
                        size="sm"
                        variant="quiet"
                        disabled={!connected || loadingStatus}
                        onClick={handleRefreshAfterGitWriteError}
                      >
                        刷新状态
                      </Button>
                    )}
                    <Button
                      size="sm"
                      variant="quiet"
                      onClick={() => setGitWriteError(null)}
                    >
                      关闭
                    </Button>
                  </>
                }
              >
                {gitWriteError.summary}
              </Notice>
            )}

            {gitWriteNotice && (
              <Notice
                compact
                tone="success"
                action={
                  <Button
                    size="sm"
                    variant="quiet"
                    onClick={() => setGitWriteNotice(null)}
                  >
                    关闭
                  </Button>
                }
              >
                {gitWriteNotice}
              </Notice>
            )}

            {canStage && (stageablePaths.length > 0 || unstageablePaths.length > 0) && (
              <div className="wgit-changes-toolbar">
                {stageablePaths.length > 0 && (
                  <Button
                    size="sm"
                    variant="quiet"
                    busy={batchStageAction === 'stage'}
                    disabled={!connected || gitWriteBusy}
                    onClick={() => void handleStageAction('stage', stageablePaths)}
                  >
                    全部暂存
                  </Button>
                )}
                {unstageablePaths.length > 0 && (
                  <Button
                    size="sm"
                    variant="quiet"
                    busy={batchStageAction === 'unstage'}
                    disabled={!connected || gitWriteBusy}
                    onClick={() => void handleStageAction('unstage', unstageablePaths)}
                  >
                    全部取消暂存
                  </Button>
                )}
              </div>
            )}

            {allChanges.length === 0 ? (
              totalChangeCount > 0 ? (
                <EmptyState
                  compact
                  icon={<FileDiff size={24} strokeWidth={1.75} />}
                  title={`有 ${totalChangeCount} 处变更，文件清单没有载入`}
                  action={
                    <Button size="sm" variant="quiet" disabled={!connected} onClick={handleRefresh}>
                      刷新
                    </Button>
                  }
                />
              ) : (
                <EmptyState
                  compact
                  icon={<FileDiff size={24} strokeWidth={1.75} />}
                  title="没有未提交的变更"
                />
              )
            ) : (
              <>
                <div className="wgit-sections">
                  {sections.map(section => {
                    if (section.items.length === 0) return null;
                    return (
                      <div key={section.key} className="wgit-section">
                        <div className="wgit-section-head">
                          <span className="wgit-section-title">{section.title}</span>
                          <span className="wgit-section-count">{section.items.length}</span>
                        </div>
                        <ul className="wgit-file-list">
                          {section.items.map(item => {
                            const { dir, base } = splitPathParts(item.path);
                            const isSelected = selectedFileKey === item.key;
                            const isRowBusy = Boolean(stageBusyPaths[item.path]);
                            return (
                              <li
                                key={item.key}
                                className={`wgit-file-row${isSelected ? ' is-selected' : ''}`}
                              >
                                <button
                                  type="button"
                                  className="wgit-file-trigger"
                                  aria-expanded={isSelected}
                                  title={item.oldPath ? `${item.oldPath} → ${item.path}` : item.path}
                                  onClick={() => handleSelectChange(item)}
                                >
                                  <span
                                    className="wgit-status-badge"
                                    data-status={item.badge}
                                    aria-label={`状态 ${item.badge}`}
                                  >
                                    {item.badge}
                                  </span>
                                  <span className="wgit-file-names">
                                    <span className="wgit-file-base">{base}</span>
                                    {dir && <span className="wgit-file-dir">{dir}</span>}
                                  </span>
                                  {(typeof item.additions === 'number' || typeof item.deletions === 'number') && (
                                    <span className="wgit-file-stats">
                                      {typeof item.additions === 'number' && item.additions > 0 && (
                                        <span className="wgit-stat-add">+{item.additions}</span>
                                      )}
                                      {typeof item.deletions === 'number' && item.deletions > 0 && (
                                        <span className="wgit-stat-del">−{item.deletions}</span>
                                      )}
                                    </span>
                                  )}
                                </button>
                                <div className="wgit-row-actions">
                                  {canStage && item.section === 'staged' && (
                                    <button
                                      type="button"
                                      className="wgit-quick-action"
                                      aria-label={`取消暂存 ${item.path}`}
                                      title="取消暂存"
                                      disabled={!connected || gitWriteBusy || isRowBusy}
                                      onClick={() => void handleStageAction('unstage', [item.path], item.path)}
                                    >
                                      <Minus size={16} strokeWidth={1.75} aria-hidden="true" />
                                    </button>
                                  )}
                                  {canStage && item.section !== 'staged' && (
                                    <button
                                      type="button"
                                      className="wgit-quick-action"
                                      aria-label={`暂存 ${item.path}`}
                                      title="暂存"
                                      disabled={!connected || gitWriteBusy || isRowBusy}
                                      onClick={() => void handleStageAction('stage', [item.path], item.path)}
                                    >
                                      <Plus size={16} strokeWidth={1.75} aria-hidden="true" />
                                    </button>
                                  )}
                                  {onQuoteText && (
                                    <button
                                      type="button"
                                      className="wgit-quick-action"
                                      aria-label={`引用 ${item.path} 到对话`}
                                      title="引用到对话"
                                      onClick={() => handleQuote(formatFileQuote(item.path), base)}
                                    >
                                      <AtSign size={16} strokeWidth={1.75} aria-hidden="true" />
                                    </button>
                                  )}
                                  {onOpenFile && item.badge !== 'D' && (
                                    <button
                                      type="button"
                                      className="wgit-quick-action"
                                      aria-label={`打开 ${item.path}`}
                                      title="打开文件"
                                      onClick={() => onOpenFile(item.path)}
                                    >
                                      <ExternalLink size={16} strokeWidth={1.75} aria-hidden="true" />
                                    </button>
                                  )}
                                </div>
                              </li>
                            );
                          })}
                        </ul>
                      </div>
                    );
                  })}
                </div>

                {selectedChange && (
                  <div className="wgit-diff-pane" aria-label={`${selectedChange.path} 差异预览`}>
                    <div className="wgit-diff-head">
                      <span className="wgit-status-badge" data-status={selectedChange.badge}>
                        {selectedChange.badge}
                      </span>
                      <span className="wgit-diff-path" title={selectedChange.path}>
                        {selectedChange.path}
                      </span>
                      <div className="wgit-diff-head-actions">
                        {onQuoteText && (
                          <button
                            type="button"
                            className="wgit-quick-action"
                            title="引用到对话"
                            aria-label={`引用 ${selectedChange.path} 到对话`}
                            onClick={() =>
                              handleQuote(
                                formatFileQuote(selectedChange.path),
                                splitPathParts(selectedChange.path).base,
                              )
                            }
                          >
                            <AtSign size={16} strokeWidth={1.75} aria-hidden="true" />
                          </button>
                        )}
                        {onOpenFile && selectedChange.badge !== 'D' && (
                          <button
                            type="button"
                            className="wgit-quick-action"
                            title="打开文件"
                            aria-label={`打开 ${selectedChange.path}`}
                            onClick={() => onOpenFile(selectedChange.path)}
                          >
                            <ExternalLink size={16} strokeWidth={1.75} aria-hidden="true" />
                          </button>
                        )}
                        <button
                          type="button"
                          className="wgit-quick-action"
                          title="收起差异"
                          aria-label="收起差异"
                          onClick={() => setSelectedFileKey(null)}
                        >
                          <X size={16} strokeWidth={1.75} aria-hidden="true" />
                        </button>
                      </div>
                    </div>

                    <div className="wgit-diff-content">
                      {activeDiffState?.loading || (connected && !statusError && activeDiffState === undefined) ? (
                        <InlineLoading>正在读取差异…</InlineLoading>
                      ) : activeDiffState?.error ? (
                        <Notice
                          compact
                          tone="error"
                          role="alert"
                          detail={activeDiffState.error}
                          action={
                            <Button size="sm" variant="quiet" disabled={!connected} onClick={() => loadFileDiff(selectedChange)}>
                              重试
                            </Button>
                          }
                        >
                          差异没有载入，请重试。
                        </Notice>
                      ) : activeDiffState?.binary ? (
                        <p className="wgit-diff-note">二进制文件，无法显示差异。</p>
                      ) : activeDiffState?.text ? (
                        <DiffView
                          text={activeDiffState.text}
                          truncated={activeDiffState.truncated}
                          label={selectedChange.path}
                        />
                      ) : (
                        <p className="wgit-diff-note">
                          {selectedChange.section === 'untracked'
                            ? '未跟踪的文件没有差异。'
                            : '没有文本差异。'}
                        </p>
                      )}
                    </div>
                  </div>
                )}
              </>
            )}

            {canCommit && stagedCount > 0 && (
              <section className="wgit-write-panel" aria-label="本地提交">
                <div className="wgit-panel-head">
                  <span className="wgit-panel-label">本地提交</span>
                  <span className="wgit-write-meta">
                    {branchLabel}
                    {resolvedHead ? ` · ${resolvedHead.slice(0, 7)}` : ' · 初始提交'}
                  </span>
                </div>
                <label className="wgit-sr-only" htmlFor={`wgit-commit-msg-${projectId}`}>
                  提交说明
                </label>
                <textarea
                  id={`wgit-commit-msg-${projectId}`}
                  className="wgit-commit-input"
                  rows={2}
                  maxLength={4096}
                  placeholder="输入提交说明…"
                  value={commitMessage}
                  disabled={!connected || committing}
                  onChange={event => {
                    setCommitMessage(event.target.value);
                    if (gitWriteError) setGitWriteError(null);
                  }}
                />
                {!confirmingCommit && (
                  <div className="wgit-write-actions">
                    <Button
                      size="sm"
                      variant="secondary"
                      icon={<GitCommitHorizontal size={14} strokeWidth={1.75} />}
                      disabled={!connected || gitWriteBusy || commitMessage.trim().length === 0}
                      onClick={handleOpenCommitConfirm}
                    >
                      {`提交（${stagedCount}）`}
                    </Button>
                  </div>
                )}
                {confirmingCommit && (
                  <div
                    className="wgit-confirm-strip"
                    data-risk="local"
                    role="region"
                    aria-label="确认提交"
                  >
                    <p className="wgit-confirm-text">
                      将 {stagedCount} 项更改提交到{' '}
                      <span className="wgit-confirm-mono">{branchLabel}</span>
                      {resolvedHead ? (
                        <>
                          （基线 <span className="wgit-confirm-mono">{resolvedHead.slice(0, 7)}</span>）
                        </>
                      ) : (
                        '（初始提交）'
                      )}
                      。
                    </p>
                    <div className="wgit-confirm-actions">
                      <Button
                        size="sm"
                        variant="secondary"
                        autoFocus
                        disabled={committing}
                        onClick={() => setConfirmingCommit(false)}
                      >
                        取消
                      </Button>
                      <Button
                        size="sm"
                        variant="primary"
                        icon={<Check size={14} strokeWidth={1.75} />}
                        busy={committing}
                        disabled={!connected || gitWriteBusy || commitMessage.trim().length === 0}
                        onClick={() => void handleConfirmCommit()}
                      >
                        确认提交
                      </Button>
                    </div>
                  </div>
                )}
              </section>
            )}

            {canPush && (
              <section className="wgit-push-panel" aria-label="推送到远端">
                <div className="wgit-panel-head">
                  <span className="wgit-panel-label wgit-panel-label--remote">远端同步</span>
                  <span className="wgit-write-meta" title={pushStatusHint}>
                    {pushStatusHint}
                  </span>
                </div>
                {!confirmingPush && (
                  <div className="wgit-write-actions">
                    <Button
                      size="sm"
                      variant="danger-quiet"
                      className="wgit-push-trigger border-destructive/40 bg-raised"
                      icon={<Upload size={14} strokeWidth={1.75} />}
                      disabled={pushDisabled}
                      onClick={handleOpenPushConfirm}
                    >
                      推送到远端
                    </Button>
                  </div>
                )}
                {confirmingPush && (
                  <div
                    className="wgit-confirm-strip"
                    data-risk="remote"
                    role="region"
                    aria-label="确认推送"
                  >
                    <p className="wgit-confirm-title">
                      <AlertTriangle size={14} strokeWidth={1.75} aria-hidden="true" />
                      <span>推送会更新远端的共享分支</span>
                    </p>
                    <p className="wgit-confirm-text">
                      将 <span className="wgit-confirm-mono">{branchLabel}</span>
                      {resolvedHead ? (
                        <>
                          （基线 <span className="wgit-confirm-mono">{resolvedHead.slice(0, 7)}</span>）
                        </>
                      ) : (
                        ' '
                      )}
                      {aheadCount > 0 ? `的 ${aheadCount} 个提交` : ''}
                      推送到{status.upstream ? <span className="wgit-confirm-mono"> {status.upstream}</span> : '远端'}。
                    </p>
                    <div className="wgit-confirm-actions">
                      <Button
                        size="sm"
                        variant="secondary"
                        autoFocus
                        disabled={pushing}
                        onClick={() => setConfirmingPush(false)}
                      >
                        取消
                      </Button>
                      <Button
                        size="sm"
                        variant="danger"
                        icon={<Upload size={14} strokeWidth={1.75} />}
                        busy={pushing}
                        disabled={pushDisabled}
                        onClick={() => void handleConfirmPush()}
                      >
                        确认推送
                      </Button>
                    </div>
                  </div>
                )}
              </section>
            )}
          </div>
        ) : isRepo && subTab === 'history' ? (
          <div className="wgit-history-view">
            {logError && (
              <Notice
                compact
                tone="error"
                role="alert"
                detail={logError}
                action={
                  <Button size="sm" variant="quiet" disabled={!connected || loadingLog} onClick={handleRefresh}>
                    重试
                  </Button>
                }
              >
                提交历史没有载入，请重试。
              </Notice>
            )}

            {loadingLog && !logLoaded ? (
              <InlineLoading>正在读取提交历史…</InlineLoading>
            ) : commits.length === 0 ? (
              <EmptyState
                compact
                icon={<GitCommitHorizontal size={24} strokeWidth={1.75} />}
                title="还没有提交"
              />
            ) : (
              <>
                <ul className="wgit-commit-list">
                  {commits.map((commit, commitIdx) => {
                    const oid = commitOidOf(commit);
                    const shortSha = commitShortShaOf(commit);
                    const author = commit.author_name || commit.author || '未知作者';
                    const relTime = formatRelativeTime(resolveCommitTimestamp(commit));
                    const isExpanded = Boolean(oid) && expandedCommitSha === oid;
                    const commitDiff = oid ? commitDiffs[oid] : undefined;
                    const changedFiles =
                      commitDiff && commitDiff.files.length > 0
                        ? commitDiff.files
                        : normalizeCommitFiles(commit.files);

                    return (
                      <li
                        key={oid || `commit-${commitIdx}`}
                        className={`wgit-commit-item${isExpanded ? ' is-expanded' : ''}`}
                      >
                        <div className="wgit-commit-row">
                          <button
                            type="button"
                            className="wgit-commit-trigger"
                            aria-expanded={isExpanded}
                            onClick={() => handleToggleCommit(commit)}
                          >
                            <ChevronRight
                              size={14}
                              strokeWidth={1.75}
                              className="wgit-commit-chevron"
                              aria-hidden="true"
                            />
                            <div className="wgit-commit-main">
                              <div className="wgit-commit-top">
                                <span className="wgit-sha-pill" title={oid || shortSha}>
                                  {shortSha}
                                </span>
                                {(commit.refs ?? []).map(ref => (
                                  <span
                                    key={ref}
                                    className="wgit-ref-pill"
                                    data-ref-kind={classifyRefKind(ref)}
                                  >
                                    {ref}
                                  </span>
                                ))}
                              </div>
                              <p className="wgit-commit-subject" title={commit.subject}>
                                {commit.subject}
                              </p>
                              <div className="wgit-commit-meta">
                                <span>{author}</span>
                                {relTime && <span>· {relTime}</span>}
                                {typeof commit.additions === 'number' && commit.additions > 0 && (
                                  <span className="wgit-stat-add">+{commit.additions}</span>
                                )}
                                {typeof commit.deletions === 'number' && commit.deletions > 0 && (
                                  <span className="wgit-stat-del">−{commit.deletions}</span>
                                )}
                              </div>
                            </div>
                          </button>

                          {onQuoteText && (
                            <div className="wgit-row-actions">
                              <button
                                type="button"
                                className="wgit-quick-action"
                                aria-label={`引用提交 ${shortSha} 到对话`}
                                title="引用到对话"
                                onClick={() => handleQuote(formatCommitQuote(commit), shortSha)}
                              >
                                <AtSign size={16} strokeWidth={1.75} aria-hidden="true" />
                              </button>
                            </div>
                          )}
                        </div>

                        {isExpanded && (
                          <div className="wgit-commit-detail">
                            {commit.body && commit.body.trim() && (
                              <p className="wgit-commit-body">{commit.body.trim()}</p>
                            )}

                            {changedFiles.length > 0 && (
                              <ul className="wgit-commit-files" aria-label="变更文件">
                                {changedFiles.map(file => {
                                  const badge = normalizeBadge(file.status || 'M', 'unstaged');
                                  const { base } = splitPathParts(file.path);
                                  return (
                                    <li key={file.path} className="wgit-commit-file-row">
                                      <span className="wgit-status-badge" data-status={badge}>
                                        {badge}
                                      </span>
                                      <span className="wgit-commit-file-path" title={file.path}>
                                        {file.path}
                                      </span>
                                      <div className="wgit-row-actions">
                                        {onQuoteText && (
                                          <button
                                            type="button"
                                            className="wgit-quick-action"
                                            title="引用到对话"
                                            aria-label={`引用 ${file.path} 到对话`}
                                            onClick={() => handleQuote(formatFileQuote(file.path), base)}
                                          >
                                            <AtSign size={16} strokeWidth={1.75} aria-hidden="true" />
                                          </button>
                                        )}
                                        {onOpenFile && badge !== 'D' && (
                                          <button
                                            type="button"
                                            className="wgit-quick-action"
                                            title="打开文件"
                                            aria-label={`打开 ${file.path}`}
                                            onClick={() => onOpenFile(file.path)}
                                          >
                                            <ExternalLink size={16} strokeWidth={1.75} aria-hidden="true" />
                                          </button>
                                        )}
                                      </div>
                                    </li>
                                  );
                                })}
                              </ul>
                            )}

                            <div className="wgit-commit-diff">
                              {commitDiff?.loading || (connected && !logError && commitDiff === undefined) ? (
                                <InlineLoading>正在读取差异…</InlineLoading>
                              ) : commitDiff?.error ? (
                                <Notice
                                  compact
                                  tone="error"
                                  role="alert"
                                  detail={commitDiff.error}
                                  action={
                                    <Button size="sm" variant="quiet" disabled={!connected} onClick={() => loadCommitDiff(commit)}>
                                      重试
                                    </Button>
                                  }
                                >
                                  差异没有载入，请重试。
                                </Notice>
                              ) : commitDiff?.binary ? (
                                <p className="wgit-diff-note">只有二进制变更，无法显示差异。</p>
                              ) : commitDiff?.text ? (
                                <DiffView
                                  text={commitDiff.text}
                                  truncated={commitDiff.truncated}
                                  label={shortSha}
                                />
                              ) : (
                                <p className="wgit-diff-note">没有文本差异。</p>
                              )}
                            </div>
                          </div>
                        )}
                      </li>
                    );
                  })}
                </ul>

                {commits.length >= logLimit && (
                  <div className="wgit-load-more">
                    <Button
                      size="sm"
                      variant="quiet"
                      disabled={!connected || loadingLog}
                      onClick={() => setLogLimit(limit => limit + 30)}
                    >
                      {loadingLog ? '正在读取…' : '加载更多'}
                    </Button>
                  </div>
                )}
              </>
            )}
          </div>
        ) : null}
      </div>
    </section>
  );
}

export default WorkspaceGitPanel;

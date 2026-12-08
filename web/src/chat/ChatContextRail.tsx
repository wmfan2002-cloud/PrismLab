import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
} from 'react';
import {
  ArrowUpRight,
  ChevronRight,
  Clock,
  Code2,
  Folder,
  FolderOpen,
  GitBranch,
  History,
  Info,
  Plus,
  Settings2,
  Terminal,
  X,
} from 'lucide-react';
import { asApiError, newId, type ApiClient } from '../api';
import type { GitStatusSnapshot } from '../shell/statusBarContext';
import { publishToast } from '../ui';
import AgentAvatar from './AgentAvatar';
import { runKey, type FeedState } from './feed/feedStore';
import {
  attentionContextFromSnapshot,
  evaluateWorkerAttention,
  sortWorkersNeedingYouFirst,
  type NeedsUserReason,
  type WorkerAttention,
} from './attentionContract';
import { displayPath, instanceName } from './labels';
import { displayInstanceModel } from './runtimeModel';
import { splitPathTail } from './paths';
import { taskName } from './taskPresentation';
import type { AgentInstance, ProjectSnapshot, WorkerCard, WriteScopeOverlapKind } from './types';
import { workerHasRunningTurn } from './collaborationTasks';
import { fileManagerLabel } from '../settings/labels';

export const CONTEXT_RAIL_WIDTH_KEY = 'prismlab:context-rail-width';
export const DEFAULT_CONTEXT_RAIL_WIDTH = 264;
export const MIN_CONTEXT_RAIL_WIDTH = 224;
export const MAX_CONTEXT_RAIL_WIDTH = 384;
export const CONTEXT_RAIL_WIDTH_STEPS = [
  224, 240, 256, 264, 272, 288, 304, 320, 336, 352, 368, 384,
] as const;

export type ContextRailWidthStep = (typeof CONTEXT_RAIL_WIDTH_STEPS)[number];

const GIT_VERSION_DEBOUNCE_MS = 450;
const GIT_VERSION_MIN_COOLDOWN_MS = 5000;
const FEEDBACK_CLEAR_MS = 5000;
const EMPTY_RUNS: FeedState['runs'] = {};

export type ChatContextRailProps = {
  api: ApiClient;
  project: ProjectSnapshot;
  instances: AgentInstance[];
  workers: WorkerCard[];
  runs?: FeedState['runs'];
  connected: boolean;
  /** Optional shared Git status owned by App so startup and focus never double-fetch `GET /git-status`. */
  gitStatus?: GitStatusSnapshot | null;
  onOpenFiles?: (initialView?: 'tree' | 'changes') => void;
  onOpenWorker?: (worker: WorkerCard) => void;
  onOpenTask?: (taskId: string, runId?: string) => void;
  onOpenTasksTab?: () => void;
  onOpenTeam?: () => void;
  /** Opens the existing model picker for one member, anchored by the caller. */
  onChooseModel?: (instanceId: string) => void;
  /** Opens the existing entry that resolves what this worker waits on (approval, question, review). */
  onResolveWorker?: (worker: WorkerCard) => void;
  onClose?: () => void;
};

type WorkspaceActionKind = 'reveal' | 'editor' | 'terminal';

type RailWorkerVisualStatus =
  | 'running'
  | 'waiting'
  | 'coordinator'
  | 'queued'
  | 'completed'
  | 'failed'
  | 'stopped';

type ClassifiedWorker = {
  worker: WorkerCard;
  index: number;
  title: string;
  actorName: string;
  runtime?: string;
  attention: WorkerAttention;
  visualStatus: RailWorkerVisualStatus;
  compactStatus: string;
  activityMs: number | null;
};

export function snapContextRailWidth(width: number): ContextRailWidthStep {
  if (!Number.isFinite(width)) return DEFAULT_CONTEXT_RAIL_WIDTH;
  const clamped = Math.max(MIN_CONTEXT_RAIL_WIDTH, Math.min(MAX_CONTEXT_RAIL_WIDTH, width));
  let best: ContextRailWidthStep = CONTEXT_RAIL_WIDTH_STEPS[0];
  let bestDelta = Math.abs(clamped - best);
  for (let index = 1; index < CONTEXT_RAIL_WIDTH_STEPS.length; index++) {
    const candidate = CONTEXT_RAIL_WIDTH_STEPS[index];
    const delta = Math.abs(clamped - candidate);
    if (delta < bestDelta) {
      best = candidate;
      bestDelta = delta;
    }
  }
  return best;
}

function readStoredRailWidth(): ContextRailWidthStep {
  try {
    const raw = window.localStorage.getItem(CONTEXT_RAIL_WIDTH_KEY);
    if (raw === null || raw.trim() === '') return DEFAULT_CONTEXT_RAIL_WIDTH;
    const parsed = Number(raw);
    if (!Number.isFinite(parsed)) return DEFAULT_CONTEXT_RAIL_WIDTH;
    return snapContextRailWidth(parsed);
  } catch {
    return DEFAULT_CONTEXT_RAIL_WIDTH;
  }
}

function saveStoredRailWidth(width: ContextRailWidthStep): void {
  try {
    window.localStorage.setItem(CONTEXT_RAIL_WIDTH_KEY, String(width));
  } catch {
    /* Storage may be unavailable in restricted tabs; keep in-memory width. */
  }
}

export function formatCompactElapsed(elapsedMs: number): string {
  const seconds = Math.max(0, Math.floor(elapsedMs / 1000));
  if (seconds < 60) return `${seconds} 秒`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes} 分钟`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours} 小时`;
  const days = Math.floor(hours / 24);
  return `${days} 天`;
}

function isAbortError(error: unknown): boolean {
  if (!error || typeof error !== 'object') return false;
  if ('code' in error && (error as { code?: unknown }).code === 'aborted') return true;
  if ('name' in error && (error as { name?: unknown }).name === 'AbortError') return true;
  return false;
}

function resolveRunActiveSinceMs(worker: WorkerCard, runs: FeedState['runs']): number | null {
  if (!worker.run_id) return null;
  const ts = runs[runKey(worker.task_id, worker.run_id)]?.active_since_ms;
  return typeof ts === 'number' && Number.isFinite(ts) && ts > 0 ? ts : null;
}

function needsUserCompactLabel(reason: NeedsUserReason | null): string {
  switch (reason) {
    case 'approval':
      return '待审批';
    case 'question':
      return '待答复';
    case 'failure':
      return '失败';
    case 'reconciliation':
      return '待核对';
    case 'review':
    case 'user_owned':
      return '待验收';
    default:
      return '待处理';
  }
}

function classifyWorker(
  worker: WorkerCard,
  index: number,
  attention: WorkerAttention,
  instances: AgentInstance[],
  runs: FeedState['runs'],
): { bucket: 'active' | 'previous'; item: ClassifiedWorker } {
  const instance = instances.find(entry => entry.instance_id === worker.instance_id);
  const title = taskName(worker);
  const actorName = worker.label || instanceName(instances, worker.instance_id, '执行者');
  const liveTurnState = worker.run_id ? runs[runKey(worker.task_id, worker.run_id)]?.turn_state ?? worker.turn_state : worker.turn_state;
  const activityMs = attention.lane === 'working' && workerHasRunningTurn(worker, liveTurnState)
    ? resolveRunActiveSinceMs(worker, runs)
    : null;
  const isRetrying = Boolean(worker.auto_retry || worker.native_retry);

  const isCompleted = worker.status === 'completed' || worker.stage?.stage === 'done';
  const isCancelled =
    worker.control === 'cancelled' ||
    worker.status === 'cancelled' ||
    Boolean(worker.withdrawal) ||
    worker.status === 'withdrawn';
  const isFailed = attention.lane === 'needs_user' && attention.reason === 'failure';
  const isInterrupted =
    !isCompleted &&
    !isCancelled &&
    !isFailed &&
    !isRetrying &&
    (worker.turn_state === 'interrupted' || worker.exit === 'interrupted');

  if (isCompleted || isFailed || isCancelled || isInterrupted) {
    const visualStatus: RailWorkerVisualStatus = isFailed
      ? 'failed'
      : isCompleted
        ? 'completed'
        : 'stopped';
    const compactStatus = isFailed
      ? '失败'
      : isCompleted
        ? '已完成'
        : isInterrupted
          ? '已中断'
          : '已取消';
    return {
      bucket: 'previous',
      item: {
        worker,
        index,
        title,
        actorName,
        runtime: instance?.runtime,
        attention,
        visualStatus,
        compactStatus,
        activityMs,
      },
    };
  }

  if (attention.lane === 'needs_user') {
    return {
      bucket: 'active',
      item: {
        worker,
        index,
        title,
        actorName,
        runtime: instance?.runtime,
        attention,
        visualStatus: 'waiting',
        compactStatus: needsUserCompactLabel(attention.reason),
        activityMs,
      },
    };
  }

  if (attention.lane === 'coordinator_only') {
    const isCoordinatorQuestion =
      Boolean(worker.pending_question) || worker.stage?.stage === 'executor_question';
    const isCoordinatorReview =
      worker.status === 'awaiting_review' || worker.stage?.stage === 'needs_review';
    const compactStatus = isCoordinatorQuestion
      ? '等主控答复'
      : isCoordinatorReview
        ? '等主控验收'
        : '交主控处理';
    return {
      bucket: 'active',
      item: {
        worker,
        index,
        title,
        actorName,
        runtime: instance?.runtime,
        attention,
        visualStatus: 'coordinator',
        compactStatus,
        activityMs,
      },
    };
  }

  if (attention.lane === 'working') {
    const isStopping = Boolean(worker.stop_state) || worker.stage?.stage === 'stopping';
    return {
      bucket: 'active',
      item: {
        worker,
        index,
        title,
        actorName,
        runtime: instance?.runtime,
        attention,
        visualStatus: isStopping ? 'stopped' : 'running',
        compactStatus: isStopping ? '停止中' : '运行中',
        activityMs,
      },
    };
  }

  if (attention.lane === 'settled') {
    const isPaused =
      worker.control === 'paused' || worker.status === 'paused' || worker.stage?.stage === 'paused';
    return {
      bucket: 'active',
      item: {
        worker,
        index,
        title,
        actorName,
        runtime: instance?.runtime,
        attention,
        visualStatus: 'stopped',
        compactStatus: isPaused ? '已暂停' : '已挂起',
        activityMs,
      },
    };
  }

  return {
    bucket: 'active',
    item: {
      worker,
      index,
      title,
      actorName,
      runtime: instance?.runtime,
      attention,
      visualStatus: 'queued',
      compactStatus: '排队中',
      activityMs,
    },
  };
}

function buildGitChangesTooltip(
  git: Extract<GitStatusSnapshot, { is_git_repo: true }>,
  totalFiles: number,
): string {
  if (totalFiles === 0) return '工作区干净';
  const details: string[] = [];
  if (git.staged_count > 0) details.push(`${git.staged_count} 个已暂存`);
  if (git.untracked_count > 0) details.push(`${git.untracked_count} 个未跟踪`);
  const countLabel = `${totalFiles}${git.truncated ? '+' : ''} 个未提交文件`;
  return details.length > 0 ? `${countLabel}（${details.join('，')}）` : countLabel;
}

function buildBranchTooltip(git: Extract<GitStatusSnapshot, { is_git_repo: true }>): string {
  const parts: string[] = [
    git.detached ? `${git.branch ?? 'HEAD'}（游离）` : `${git.branch ?? 'HEAD'}`,
  ];
  if (git.ahead > 0) parts.push(`领先 ${git.ahead} 个提交`);
  if (git.behind > 0) parts.push(`落后 ${git.behind} 个提交`);
  return parts.join(' · ');
}

function memberModelLabel(instance: AgentInstance): string {
  return displayInstanceModel(instance);
}

function memberRuntimeLabel(instance: AgentInstance): string {
  return instance.runtime_label?.trim() || instance.runtime;
}

function memberAvailabilityLabel(availability: AgentInstance['availability']): string | null {
  switch (availability) {
    case 'requires_authorization':
      return '需授权';
    case 'missing':
      return '未安装';
    case 'unsupported':
      return '不支持';
    case 'needs_check':
      return '待检测';
    default:
      return null;
  }
}

/** The in-place primary action for a worker waiting on the user; null when nothing waits on the user. */
function resolveActionLabel(attention: WorkerAttention): string | null {
  if (!attention.needsUser) return null;
  switch (attention.reason) {
    case 'approval':
      return '审批';
    case 'question':
      return '答复';
    case 'review':
    case 'user_owned':
      return '验收';
    case 'reconciliation':
      return '核对';
    default:
      return '处理';
  }
}

function RailGroup({
  headingId,
  title,
  chip,
  actions,
  children,
}: {
  headingId: string;
  title: string;
  chip?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
}) {
  return (
    <section className="ccr-group" aria-labelledby={headingId}>
      <div className="ccr-group-heading">
        <h3 id={headingId} className="ccr-group-title">{title}</h3>
        {chip}
        {actions && <div className="ccr-group-actions">{actions}</div>}
      </div>
      <div className="ccr-group-rows">{children}</div>
    </section>
  );
}

/**
 * Right-hand T3 Code-style floating context card for PrismLab's main conversation view:
 * one card in three groups (current work, team, workspace). Worker rows and executors with
 * active/previous runs open their detail thread in 1 click, with a secondary chevron toggle
 * for inline summary/actions and member metadata.
 * Strict CSP: zero inline styles; discrete width steps via `data-rail-width` (224..384, default 264).
 */
export default function ChatContextRail({
  api,
  project,
  instances,
  workers,
  runs = EMPTY_RUNS,
  connected,
  gitStatus: externalGitStatus,
  onOpenFiles,
  onOpenWorker,
  onOpenTask,
  onOpenTasksTab,
  onOpenTeam,
  onChooseModel,
  onResolveWorker,
  onClose,
}: ChatContextRailProps) {
  const workHeadingId = useId();
  const teamHeadingId = useId();
  const workspaceHeadingId = useId();

  // Resizable width state (persisted in localStorage, zero inline styles).
  const [railWidth, setRailWidth] = useState<ContextRailWidthStep>(readStoredRailWidth);
  const [resizing, setResizing] = useState(false);
  const draggingRef = useRef(false);
  const dragOriginRef = useRef<{ clientX: number; startWidth: number } | null>(null);

  // Workspace action busy & subtle error feedback state.
  const [busyAction, setBusyAction] = useState<WorkspaceActionKind | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const feedbackTimerRef = useRef<number | null>(null);
  const [teamEnabled, setTeamEnabled] = useState(true);
  const [teamToggleState, setTeamToggleState] = useState<'loading' | 'ready' | 'error'>('loading');
  const [teamToggleBusy, setTeamToggleBusy] = useState(false);
  const teamScope = `${project.project_id}:${project.conversation_id ?? 'default'}`;
  const teamScopeRef = useRef(teamScope);
  teamScopeRef.current = teamScope;
  const readTeamEnabled = useCallback(async () => {
    const expectedScope = teamScope;
    setTeamToggleState('loading');
    try {
      const state = await api.teamEnabled(project.project_id);
      if (teamScopeRef.current !== expectedScope) return null;
      setTeamEnabled(state.enabled);
      setTeamToggleState('ready');
      return state;
    } catch {
      if (teamScopeRef.current === expectedScope) setTeamToggleState('error');
      return null;
    }
  }, [api, project.project_id, teamScope]);

  // Quiet Git status state (auto-hidden when not a git repo or unavailable).
  const hasExternalGitStatus = externalGitStatus !== undefined;
  const [internalGitStatus, setInternalGitStatus] = useState<GitStatusSnapshot | null>(null);
  const gitStatus = hasExternalGitStatus ? externalGitStatus : internalGitStatus;
  const lastFetchedProjectRef = useRef<string | null>(null);
  const lastGitFetchAtRef = useRef(0);
  const gitTimerRef = useRef<number | null>(null);
  const gitTimerKindRef = useRef<'debounce' | 'cooldown' | null>(null);
  const gitControllerRef = useRef<AbortController | null>(null);
  const gitMountedRef = useRef(true);
  const apiRef = useRef(api);
  apiRef.current = api;
  const projectIdRef = useRef(project.project_id);
  projectIdRef.current = project.project_id;

  // In-place disclosure: one task row, one team member and the overlap notice at a time.
  const [expandedWorkerId, setExpandedWorkerId] = useState<string | null>(null);
  const [expandedMemberId, setExpandedMemberId] = useState<string | null>(null);
  const [previousExpanded, setPreviousExpanded] = useState(false);
  const [scopeExpanded, setScopeExpanded] = useState(false);

  // Live clock for elapsed duration formatting on active runs with a real start time.
  const [nowMs, setNowMs] = useState(() => Date.now());

  useEffect(() => {
    saveStoredRailWidth(railWidth);
  }, [railWidth]);

  useEffect(() => {
    gitMountedRef.current = true;
    return () => {
      gitMountedRef.current = false;
      if (draggingRef.current) {
        draggingRef.current = false;
        delete document.body.dataset.resizing;
      }
      if (feedbackTimerRef.current !== null) {
        window.clearTimeout(feedbackTimerRef.current);
        feedbackTimerRef.current = null;
      }
      if (gitTimerRef.current !== null) {
        window.clearTimeout(gitTimerRef.current);
        gitTimerRef.current = null;
        gitTimerKindRef.current = null;
      }
      gitControllerRef.current?.abort();
      gitControllerRef.current = null;
      lastFetchedProjectRef.current = null;
      lastGitFetchAtRef.current = 0;
    };
  }, []);

  // Reset per-project disclosure and transient feedback when switching projects.
  useEffect(() => {
    setActionError(null);
    setExpandedWorkerId(null);
    setExpandedMemberId(null);
    setPreviousExpanded(false);
    setScopeExpanded(false);
    if (feedbackTimerRef.current !== null) {
      window.clearTimeout(feedbackTimerRef.current);
      feedbackTimerRef.current = null;
    }
  }, [project.project_id]);

  useEffect(() => {
    setTeamToggleBusy(false);
    setTeamToggleState('loading');
    if (!connected) return;
    void readTeamEnabled();
  }, [connected, project.project_id, project.conversation_id, readTeamEnabled]);

  // Quietly fetch git status when connected & project changes unless parent supplies shared gitStatus; throttle version-only refreshes to >= 5s.
  useEffect(() => {
    const cancelPending = () => {
      if (gitTimerRef.current !== null) {
        window.clearTimeout(gitTimerRef.current);
        gitTimerRef.current = null;
        gitTimerKindRef.current = null;
      }
    };
    if (hasExternalGitStatus) {
      cancelPending();
      gitControllerRef.current?.abort();
      gitControllerRef.current = null;
      return;
    }

    const projectChanged = lastFetchedProjectRef.current !== project.project_id;
    if (projectChanged) {
      cancelPending();
      gitControllerRef.current?.abort();
      gitControllerRef.current = null;
      setInternalGitStatus(null);
    }
    if (!connected || !project.project_id) {
      cancelPending();
      gitControllerRef.current?.abort();
      gitControllerRef.current = null;
      return;
    }

    const runFetch = (isProjectChange: boolean) => {
      gitTimerRef.current = null;
      gitTimerKindRef.current = null;
      gitControllerRef.current?.abort();
      const controller = new AbortController();
      gitControllerRef.current = controller;
      const activeApi = apiRef.current;
      const activeProjectId = projectIdRef.current;
      lastFetchedProjectRef.current = activeProjectId;
      lastGitFetchAtRef.current = Date.now();
      void activeApi
        .gitStatus(activeProjectId, controller.signal)
        .then(snapshot => {
          if (!gitMountedRef.current || controller.signal.aborted || projectIdRef.current !== activeProjectId || apiRef.current !== activeApi) return;
          setInternalGitStatus(snapshot);
        })
        .catch(error => {
          if (!gitMountedRef.current || controller.signal.aborted || isAbortError(error)) return;
          if (isProjectChange && projectIdRef.current === activeProjectId && apiRef.current === activeApi) {
            setInternalGitStatus(null);
          }
        });
    };

    if (projectChanged) {
      runFetch(true);
      return;
    }

    const elapsed = Date.now() - lastGitFetchAtRef.current;
    if (elapsed < GIT_VERSION_MIN_COOLDOWN_MS) {
      if (gitTimerRef.current !== null && gitTimerKindRef.current === 'cooldown') return;
      cancelPending();
      gitTimerKindRef.current = 'cooldown';
      gitTimerRef.current = window.setTimeout(
        () => runFetch(false),
        Math.max(GIT_VERSION_DEBOUNCE_MS, GIT_VERSION_MIN_COOLDOWN_MS - elapsed),
      );
      return;
    }

    cancelPending();
    gitTimerKindRef.current = 'debounce';
    gitTimerRef.current = window.setTimeout(() => runFetch(false), GIT_VERSION_DEBOUNCE_MS);
  }, [api, connected, hasExternalGitStatus, project.project_id, project.version]);

  const showActionFeedback = useCallback((message: string) => {
    setActionError(message);
    if (feedbackTimerRef.current !== null) {
      window.clearTimeout(feedbackTimerRef.current);
    }
    feedbackTimerRef.current = window.setTimeout(() => {
      setActionError(null);
      feedbackTimerRef.current = null;
    }, FEEDBACK_CLEAR_MS);
    publishToast({
      message,
      tone: 'error',
      projectId: project.project_id,
    });
  }, [project.project_id]);

  const fileManager = fileManagerLabel();

  const runWorkspaceAction = useCallback(
    async (kind: WorkspaceActionKind) => {
      if (!connected || busyAction !== null) return;
      setBusyAction(kind);
      setActionError(null);
      try {
        if (kind === 'reveal') {
          const result = await api.revealWorkspacePath(project.project_id);
          if (!result.opened) {
            showActionFeedback(`未能在${fileManager}中打开工作区`);
          }
        } else if (kind === 'editor') {
          const result = await api.openWorkspaceFileEditor(project.project_id, { path: '.' });
          if (!result.opened) {
            showActionFeedback(result.message || '未检测到可用的本地编辑器');
          }
        } else {
          const result = await api.openWorkspaceTerminal(project.project_id);
          if (!result.opened) {
            showActionFeedback('未能在终端中打开工作区');
          }
        }
      } catch (error) {
        showActionFeedback(asApiError(error).message);
      } finally {
        setBusyAction(null);
      }
    },
    [api, busyAction, connected, fileManager, project.project_id, showActionFeedback],
  );

  const { activeWorkers, previousWorkers, failedPreviousCount, hasLiveElapsed } = useMemo(() => {
    const attentionCtx = attentionContextFromSnapshot(project);
    const orderedWorkers = sortWorkersNeedingYouFirst(workers, attentionCtx);
    const active: ClassifiedWorker[] = [];
    const previous: ClassifiedWorker[] = [];
    for (let index = 0; index < orderedWorkers.length; index++) {
      const worker = orderedWorkers[index];
      const attention = evaluateWorkerAttention(worker, attentionCtx);
      const classified = classifyWorker(worker, index, attention, instances, runs);
      if (classified.bucket === 'active') active.push(classified.item);
      else previous.push(classified.item);
    }
    const failedCount = previous.filter(item => item.visualStatus === 'failed').length;
    const needsTick = active.some(
      item =>
        item.activityMs !== null &&
        item.attention.lane === 'working' &&
        item.visualStatus === 'running',
    );
    return {
      activeWorkers: active,
      previousWorkers: previous,
      failedPreviousCount: failedCount,
      hasLiveElapsed: needsTick,
    };
  }, [instances, project, runs, workers]);

  useEffect(() => {
    if (!hasLiveElapsed) return;
    if (typeof document === 'undefined' || !document.hidden) {
      setNowMs(Date.now());
    }
    const tick = () => {
      if (typeof document !== 'undefined' && document.hidden) return;
      setNowMs(Date.now());
    };
    const timer = window.setInterval(tick, 1000);
    const onVisibility = () => {
      if (!document.hidden) setNowMs(Date.now());
    };
    if (typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', onVisibility);
    }
    return () => {
      window.clearInterval(timer);
      if (typeof document !== 'undefined') {
        document.removeEventListener('visibilitychange', onVisibility);
      }
    };
  }, [hasLiveElapsed]);

  const stopResizing = useCallback(() => {
    draggingRef.current = false;
    dragOriginRef.current = null;
    setResizing(false);
    delete document.body.dataset.resizing;
  }, []);

  const handleResizePointerDown = useCallback(
    (event: PointerEvent<HTMLDivElement>) => {
      if (event.button !== 0) return;
      draggingRef.current = true;
      dragOriginRef.current = { clientX: event.clientX, startWidth: railWidth };
      setResizing(true);
      document.body.dataset.resizing = 'true';
      event.currentTarget.setPointerCapture?.(event.pointerId);
      event.preventDefault();
    },
    [railWidth],
  );

  const handleResizePointerMove = useCallback((event: PointerEvent<HTMLDivElement>) => {
    if (!draggingRef.current || !dragOriginRef.current) return;
    const delta = dragOriginRef.current.clientX - event.clientX;
    const nextWidth = snapContextRailWidth(dragOriginRef.current.startWidth + delta);
    setRailWidth(nextWidth);
  }, []);

  const handleResizePointerUp = useCallback(
    (event: PointerEvent<HTMLDivElement>) => {
      stopResizing();
      if (
        typeof event.currentTarget.hasPointerCapture === 'function' &&
        event.currentTarget.hasPointerCapture(event.pointerId)
      ) {
        event.currentTarget.releasePointerCapture?.(event.pointerId);
      }
    },
    [stopResizing],
  );

  const handleResizeDoubleClick = useCallback(() => {
    setRailWidth(DEFAULT_CONTEXT_RAIL_WIDTH);
  }, []);

  const handleResizeKeyDown = useCallback((event: KeyboardEvent<HTMLDivElement>) => {
    if (event.nativeEvent.isComposing) return;
    const currentIndex = CONTEXT_RAIL_WIDTH_STEPS.indexOf(railWidth);
    const safeIndex = currentIndex >= 0 ? currentIndex : CONTEXT_RAIL_WIDTH_STEPS.indexOf(DEFAULT_CONTEXT_RAIL_WIDTH);
    if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
      event.preventDefault();
      // Left edge handle: ArrowLeft expands rail width, ArrowRight narrows it.
      const delta = event.key === 'ArrowLeft' ? 1 : -1;
      const nextIndex = Math.max(0, Math.min(CONTEXT_RAIL_WIDTH_STEPS.length - 1, safeIndex + delta));
      setRailWidth(CONTEXT_RAIL_WIDTH_STEPS[nextIndex]);
    } else if (event.key === 'Home') {
      event.preventDefault();
      setRailWidth(MIN_CONTEXT_RAIL_WIDTH);
    } else if (event.key === 'End') {
      event.preventDefault();
      setRailWidth(MAX_CONTEXT_RAIL_WIDTH);
    }
  }, [railWidth]);

  const workspaceTooltip = displayPath(project.workspace);
  const workspaceDisplayName =
    project.name.trim() || splitPathTail(project.workspace).tail || '工作区';

  const repoGit = gitStatus && gitStatus.is_git_repo ? gitStatus : null;
  const totalGitFiles = repoGit
    ? Math.max(repoGit.dirty_count ?? 0, repoGit.files?.length ?? 0)
    : 0;
  const gitPositiveCount = repoGit
    ? repoGit.staged_count > 0
      ? repoGit.staged_count
      : repoGit.untracked_count > 0
        ? repoGit.untracked_count
        : 0
    : 0;
  const gitPositiveLabel = repoGit
    ? repoGit.staged_count > 0
      ? `${repoGit.staged_count} 个已暂存`
      : `${repoGit.untracked_count} 个未跟踪`
    : '';

  const runningCount = activeWorkers.filter(item => item.visualStatus === 'running').length;
  const needsUserCount = activeWorkers.filter(item => item.attention.needsUser).length;
  const writeScopeWarnings = project.write_scope_warnings ?? [];
  const toggleTeam = () => {
    if (!connected || teamToggleBusy || teamToggleState === 'loading') return;
    if (teamToggleState === 'error') {
      void readTeamEnabled();
      return;
    }
    const expectedScope = teamScope;
    setTeamToggleBusy(true);
    void api.setTeamEnabled(project.project_id, { command_id: newId('command'), enabled: !teamEnabled })
      .then(state => {
        if (teamScopeRef.current !== expectedScope) return;
        setTeamEnabled(state.enabled);
        publishToast({
          id: 'chat-team-enabled',
          message: state.enabled
            ? '团队已开启。'
            : runningCount > 0
              ? '团队已关闭；正在运行和排队的任务会继续，后续不再派工。'
              : '团队已关闭；已派发任务会继续，后续不再派工。',
          tone: 'success',
        });
      })
      .catch(async error => {
        if (teamScopeRef.current !== expectedScope) return;
        const current = await readTeamEnabled();
        if (teamScopeRef.current === expectedScope) {
          publishToast({
            id: 'chat-team-enabled-error',
            message: current
              ? `团队切换请求失败，当前状态已重新读取为${current.enabled ? '开启' : '关闭'}：${asApiError(error).message}`
              : `团队切换结果尚未确认：${asApiError(error).message}；点团队状态可重新读取。`,
            tone: 'error',
          });
        }
      })
      .finally(() => {
        if (teamScopeRef.current === expectedScope) setTeamToggleBusy(false);
      });
  };

  const teamMembers = useMemo(() => {
    const byId = new Map(instances.map(item => [item.instance_id, item]));
    const coordinator = project.coordinator?.instance_id
      ? byId.get(project.coordinator.instance_id) ?? null
      : null;
    const explicit: AgentInstance[] = [];
    const seenExplicit = new Set<string>();
    for (const id of project.executor_ids) {
      if (seenExplicit.has(id)) continue;
      const found = byId.get(id);
      if (found) {
        seenExplicit.add(id);
        explicit.push(found);
      }
    }
    // An automatic team follows the assistants that can run now (AGENTS.md §2.1); the service holds the exact roster.
    const automatic = explicit.length === 0;
    const seenAutomatic = new Set<string>();
    const executors = automatic
      ? instances.filter(item => {
        if (item.instance_id === coordinator?.instance_id || seenAutomatic.has(item.instance_id)) return false;
        if (item.availability !== 'available' || !item.roles.includes('executor')) return false;
        seenAutomatic.add(item.instance_id);
        return true;
      })
      : explicit;
    return { coordinator, executors, automatic };
  }, [instances, project.coordinator, project.executor_ids]);

  const memberWorkerByInstanceId = useMemo(() => {
    const byInstance = new Map<string, ClassifiedWorker>();
    const fromActive = new Set<string>();
    // Priority 1: active workers (already ordered needs_user -> working/queued).
    for (const item of activeWorkers) {
      const id = item.worker.instance_id;
      if (id && !byInstance.has(id)) {
        byInstance.set(id, item);
        fromActive.add(id);
      }
    }
    // Priority 2: most recent previous worker for instances with no active run.
    for (const item of previousWorkers) {
      const id = item.worker.instance_id;
      if (!id || fromActive.has(id)) continue;
      const existing = byInstance.get(id);
      if (!existing) {
        byInstance.set(id, item);
        continue;
      }
      const currentTs = item.worker.stage?.last_activity_ms ?? null;
      const existingTs = existing.worker.stage?.last_activity_ms ?? null;
      if (currentTs !== null && (existingTs === null || currentTs > existingTs)) {
        byInstance.set(id, item);
      }
    }
    return byInstance;
  }, [activeWorkers, previousWorkers]);

  const firstNeedsUser = activeWorkers.find(item => item.attention.needsUser) ?? null;

  const closeButton = onClose ? (
    <button
      type="button"
      className="ccr-icon-btn"
      aria-label="收起卡片"
      title="收起卡片"
      onClick={onClose}
    >
      <X size={14} strokeWidth={1.75} aria-hidden="true" />
    </button>
  ) : null;

  const overlapKindLabel = (kind: WriteScopeOverlapKind): string => {
    switch (kind) {
      case 'ExactFile':
        return '同路径';
      case 'ParentDirectory':
        return '同目录';
      case 'WorkspaceWide':
        return '工作区范围';
      default:
        return '范围重叠';
    }
  };

  const openWorkerDetail = (item: ClassifiedWorker) => {
    if (onOpenWorker) onOpenWorker(item.worker);
    else if (onOpenTask) onOpenTask(item.worker.task_id, item.worker.run_id ?? undefined);
  };

  const renderWorkerRow = (item: ClassifiedWorker, isPrevious: boolean) => {
    const elapsedText =
      item.activityMs !== null ? formatCompactElapsed(Math.max(0, nowMs - item.activityMs)) : null;
    const showElapsed = !isPrevious && item.visualStatus === 'running' && item.attention.lane === 'working' && elapsedText !== null;
    const expanded = expandedWorkerId === item.worker.task_id;
    const detail = item.worker.current_goal?.trim() || item.worker.goal?.trim() || '';
    const canOpenDetail = Boolean(onOpenWorker || onOpenTask);
    const resolveLabel = onResolveWorker ? resolveActionLabel(item.attention) : null;
    // Approvals and questions have their own dialogs; every other wait is handled on the worker detail page.
    const resolveOpensDetail = resolveLabel !== null
      && item.attention.reason !== 'approval'
      && item.attention.reason !== 'question';

    return (
      <li
        key={`${item.worker.task_id}:${item.worker.run_id ?? 'pending'}:${item.index}`}
        className="ccr-session-item"
        data-attention-lane={item.attention.lane}
        data-attention-reason={item.attention.reason ?? undefined}
        data-needs-user={item.attention.needsUser ? 'true' : undefined}
      >
        <div className="ccr-session-row-wrap">
          <button
            type="button"
            className="ccr-row ccr-session-row"
            aria-expanded={canOpenDetail ? undefined : expanded}
            title={canOpenDetail ? `点击打开 ${item.title}` : item.title}
            onClick={() => {
              if (canOpenDetail) openWorkerDetail(item);
              else setExpandedWorkerId(current => (current === item.worker.task_id ? null : item.worker.task_id));
            }}
          >
            <span className="ccr-avatar-wrap" data-status={item.visualStatus}>
              <AgentAvatar runtime={item.runtime} className="ccr-agent-avatar" />
              <span className="ccr-avatar-dot" />
            </span>
            <span className="ccr-row-label">{item.title}</span>
            {showElapsed ? (
              <span className="ccr-row-meta ccr-mono">{elapsedText}</span>
            ) : (
              <span
                className={
                  item.visualStatus === 'failed'
                    ? 'ccr-row-meta ccr-meta-danger'
                    : item.attention.needsUser
                      ? 'ccr-row-meta ccr-meta-warn'
                      : 'ccr-row-meta'
                }
              >
                {item.compactStatus}
              </span>
            )}
            {!canOpenDetail && (
              <ChevronRight
                size={14}
                strokeWidth={1.75}
                className="ccr-chevron"
                data-expanded={expanded ? 'true' : undefined}
                aria-hidden="true"
              />
            )}
          </button>
          {canOpenDetail && (
            <button
              type="button"
              className="ccr-icon-btn ccr-session-info-btn"
              aria-expanded={expanded}
              aria-label={`展开 ${item.title} 摘要`}
              title="展开摘要与快捷操作"
              onClick={() => setExpandedWorkerId(current => (current === item.worker.task_id ? null : item.worker.task_id))}
            >
              <ChevronRight
                size={14}
                strokeWidth={1.75}
                className="ccr-chevron"
                data-expanded={expanded ? 'true' : undefined}
                aria-hidden="true"
              />
            </button>
          )}
        </div>
        {expanded && (
          <div className="ccr-inline">
            <p className="ccr-inline-line">
              <span className="ccr-inline-key">执行者</span>
              {item.actorName}
            </p>
            <p className="ccr-inline-line">
              <span className="ccr-inline-key">状态</span>
              {item.compactStatus}
              {elapsedText && item.visualStatus === 'running' ? ` · ${elapsedText}` : ''}
            </p>
            {detail && (
              <p className="ccr-inline-line ccr-inline-goal">
                <span className="ccr-inline-key">目标</span>
                <span className="ccr-inline-value">{detail}</span>
              </p>
            )}
            {(resolveLabel || canOpenDetail) && (
              <div className="ccr-inline-actions">
                {resolveLabel && onResolveWorker && (
                  <button
                    type="button"
                    className="ccr-chip-btn"
                    data-variant="primary"
                    onClick={() => onResolveWorker(item.worker)}
                  >
                    {resolveLabel}
                  </button>
                )}
                {canOpenDetail && !resolveOpensDetail && (
                  <button
                    type="button"
                    className="ccr-chip-btn"
                    onClick={() => openWorkerDetail(item)}
                  >
                    查看详情
                  </button>
                )}
              </div>
            )}
          </div>
        )}
      </li>
    );
  };

  const renderMemberRow = (instance: AgentInstance, role: 'coordinator' | 'executor') => {
    const expanded = expandedMemberId === instance.instance_id;
    const roleLabel = role === 'coordinator' ? '主控' : '执行者';
    const availabilityLabel = memberAvailabilityLabel(instance.availability);
    const canOpenDetail = Boolean(onOpenWorker || onOpenTask);
    const matchedWorker = memberWorkerByInstanceId.get(instance.instance_id) ?? null;
    const directOpenExecutor = role === 'executor' && matchedWorker !== null && canOpenDetail;
    const showCoordinatorWorkerChip = role === 'coordinator' && matchedWorker !== null && canOpenDetail;

    return (
      <div key={`${role}:${instance.instance_id}`} className="ccr-member">
        {directOpenExecutor ? (
          <div className="ccr-member-row-wrap">
            <button
              type="button"
              className="ccr-row ccr-member-row"
              title={`点击打开 ${instance.label} · ${matchedWorker.title}`}
              onClick={() => openWorkerDetail(matchedWorker)}
            >
              <span className="ccr-avatar-wrap" data-status={matchedWorker.visualStatus}>
                <AgentAvatar runtime={instance.runtime} className="ccr-agent-avatar" />
                <span className="ccr-avatar-dot" />
              </span>
              <span className="ccr-row-label">{instance.label}</span>
              <span className={availabilityLabel ? 'ccr-row-meta ccr-meta-warn' : 'ccr-row-meta'}>
                {availabilityLabel ?? roleLabel}
              </span>
            </button>
            <button
              type="button"
              className="ccr-icon-btn ccr-member-info-btn"
              aria-expanded={expanded}
              aria-label={`${instance.label} 配置与模型`}
              title="查看模型与配置"
              onClick={() => setExpandedMemberId(current => (current === instance.instance_id ? null : instance.instance_id))}
            >
              <ChevronRight
                size={14}
                strokeWidth={1.75}
                className="ccr-chevron"
                data-expanded={expanded ? 'true' : undefined}
                aria-hidden="true"
              />
            </button>
          </div>
        ) : (
          <button
            type="button"
            className="ccr-row ccr-member-row"
            aria-expanded={expanded}
            title={`${instance.label} · ${roleLabel}`}
            onClick={() => setExpandedMemberId(current => (current === instance.instance_id ? null : instance.instance_id))}
          >
            <AgentAvatar runtime={instance.runtime} className="ccr-agent-avatar" />
            <span className="ccr-row-label">{instance.label}</span>
            <span className={availabilityLabel ? 'ccr-row-meta ccr-meta-warn' : 'ccr-row-meta'}>
              {availabilityLabel ?? roleLabel}
            </span>
            <ChevronRight
              size={14}
              strokeWidth={1.75}
              className="ccr-chevron"
              data-expanded={expanded ? 'true' : undefined}
              aria-hidden="true"
            />
          </button>
        )}
        {expanded && (
          <div className="ccr-inline">
            <p className="ccr-inline-line">
              <span className="ccr-inline-key">角色</span>
              {roleLabel}
              {availabilityLabel ? ` · ${availabilityLabel}` : ''}
            </p>
            <p className="ccr-inline-line">
              <span className="ccr-inline-key">模型</span>
              {memberModelLabel(instance)}
            </p>
            {instance.reasoning_effort && (
              <p className="ccr-inline-line">
                <span className="ccr-inline-key">思考</span>
                {instance.reasoning_effort}
              </p>
            )}
            <p className="ccr-inline-line">
              <span className="ccr-inline-key">运行时</span>
              {memberRuntimeLabel(instance)}
            </p>
            {(showCoordinatorWorkerChip || onChooseModel || onOpenTeam) && (
              <div className="ccr-inline-actions">
                {showCoordinatorWorkerChip && (
                  <button
                    type="button"
                    className="ccr-chip-btn"
                    onClick={() => openWorkerDetail(matchedWorker)}
                  >
                    查看执行会话
                  </button>
                )}
                {onChooseModel && (
                  <button
                    type="button"
                    className="ccr-chip-btn"
                    onClick={() => onChooseModel(instance.instance_id)}
                  >
                    换模型
                  </button>
                )}
                {onOpenTeam && (
                  <button type="button" className="ccr-chip-btn" onClick={onOpenTeam}>
                    团队设置
                  </button>
                )}
              </div>
            )}
          </div>
        )}
      </div>
    );
  };

  const workspaceRow = (initialView: 'tree' | 'changes') => onOpenFiles?.(initialView);

  const hasWork = activeWorkers.length > 0 || previousWorkers.length > 0 || writeScopeWarnings.length > 0;

  return (
    <aside
      className="chat-context-rail"
      data-rail-width={railWidth}
      data-resizing={resizing ? 'true' : undefined}
      aria-label="上下文与协作"
    >
      <div
        className="ccr-resize-handle"
        role="separator"
        aria-label="卡片宽度"
        aria-orientation="vertical"
        aria-valuemin={MIN_CONTEXT_RAIL_WIDTH}
        aria-valuemax={MAX_CONTEXT_RAIL_WIDTH}
        aria-valuenow={railWidth}
        aria-valuetext={`${railWidth} 像素`}
        tabIndex={0}
        title="拖动调整宽度，方向键微调，双击恢复"
        onPointerDown={handleResizePointerDown}
        onPointerMove={handleResizePointerMove}
        onPointerUp={handleResizePointerUp}
        onPointerCancel={stopResizing}
        onLostPointerCapture={stopResizing}
        onDoubleClick={handleResizeDoubleClick}
        onKeyDown={handleResizeKeyDown}
      />

      <div className="ccr-card" data-context-rail-card="">
        {hasWork && (
          <RailGroup
            headingId={workHeadingId}
            title="当前工作"
            chip={needsUserCount > 0 && firstNeedsUser ? (
              <button
                type="button"
                className="ccr-group-chip"
                data-tone="amber"
                title="展开待你处理的任务"
                onClick={() => setExpandedWorkerId(firstNeedsUser.worker.task_id)}
              >
                {needsUserCount} 项待你处理
              </button>
            ) : runningCount > 0 ? (
              <span className="ccr-group-chip" data-tone="live">{runningCount} 项运行中</span>
            ) : undefined}
            actions={onOpenTasksTab || closeButton ? (
              <>
                {onOpenTasksTab && (
                  <button
                    type="button"
                    className="ccr-icon-btn"
                    aria-label="全部任务"
                    title="全部任务"
                    onClick={onOpenTasksTab}
                  >
                    <ArrowUpRight size={14} strokeWidth={1.75} aria-hidden="true" />
                  </button>
                )}
                {closeButton}
              </>
            ) : undefined}
          >
            {writeScopeWarnings.length > 0 && (
              <>
                <button
                  type="button"
                  className="ccr-row ccr-scope-toggle"
                  aria-expanded={scopeExpanded}
                  title="共享工作区里并行任务写入范围重叠"
                  onClick={() => setScopeExpanded(current => !current)}
                >
                  <Info size={14} strokeWidth={1.75} className="ccr-row-icon" aria-hidden="true" />
                  <span className="ccr-row-label">写入范围重叠</span>
                  <span className="ccr-row-count">{writeScopeWarnings.length}</span>
                  <ChevronRight
                    size={14}
                    strokeWidth={1.75}
                    className="ccr-chevron"
                    data-expanded={scopeExpanded ? 'true' : undefined}
                    aria-hidden="true"
                  />
                </button>
                {scopeExpanded && (
                  <ul className="ccr-scope-list" aria-label="写入范围重叠的路径">
                    {writeScopeWarnings.map((warning, index) => (
                      <li
                        key={`${warning.overlap_kind}:${warning.normalized_scope}:${index}`}
                        className="ccr-scope-item"
                      >
                        <div className="ccr-scope-path-row">
                          <code className="ccr-scope-path">{warning.normalized_scope}</code>
                          <span className="ccr-scope-kind">{overlapKindLabel(warning.overlap_kind)}</span>
                        </div>
                        {warning.participants.length > 0 && (
                          <div className="ccr-scope-participants">
                            {warning.participants.map((participant, participantIndex) => {
                              const matchedWorker = workers.find(w => w.task_id === participant.task_id);
                              const actorLabel = participant.label?.trim()
                                || (participant.instance_id ? instanceName(instances, participant.instance_id) : '')
                                || participant.task_id;
                              const canOpen = Boolean(onOpenTask || (onOpenWorker && matchedWorker));
                              const participantTitle = `${actorLabel} · ${warning.normalized_scope}`;
                              const participantKey = `${participant.task_id}:${participant.run_id ?? 'pending'}:${participantIndex}`;
                              return canOpen ? (
                                <button
                                  key={participantKey}
                                  type="button"
                                  className="ccr-scope-participant"
                                  title={participantTitle}
                                  onClick={() => {
                                    if (onOpenTask) onOpenTask(participant.task_id, participant.run_id ?? undefined);
                                    else if (onOpenWorker && matchedWorker) onOpenWorker(matchedWorker);
                                  }}
                                >
                                  {actorLabel}
                                </button>
                              ) : (
                                <span
                                  key={participantKey}
                                  className="ccr-scope-participant ccr-scope-participant-static"
                                  title={participantTitle}
                                >
                                  {actorLabel}
                                </span>
                              );
                            })}
                          </div>
                        )}
                      </li>
                    ))}
                  </ul>
                )}
              </>
            )}

            {activeWorkers.length > 0 && (
              <ul className="ccr-session-list" aria-label="当前任务">
                {activeWorkers.map(item => renderWorkerRow(item, false))}
              </ul>
            )}

            {previousWorkers.length > 0 && (
              <div className="ccr-previous-group">
                <button
                  type="button"
                  className="ccr-row ccr-previous-toggle"
                  aria-expanded={previousExpanded}
                  title="之前的任务"
                  onClick={() => setPreviousExpanded(current => !current)}
                >
                  <History size={16} strokeWidth={1.75} className="ccr-row-icon" aria-hidden="true" />
                  <span className="ccr-row-label">之前的任务</span>
                  {failedPreviousCount > 0 && (
                    <span className="ccr-failed-count">{failedPreviousCount} 失败</span>
                  )}
                  <span className="ccr-row-count">{previousWorkers.length}</span>
                  <ChevronRight
                    size={14}
                    strokeWidth={1.75}
                    className="ccr-chevron"
                    data-expanded={previousExpanded ? 'true' : undefined}
                    aria-hidden="true"
                  />
                </button>
                {previousExpanded && (
                  <ul className="ccr-session-list ccr-previous-list" aria-label="之前的任务列表">
                    {previousWorkers.map(item => renderWorkerRow(item, true))}
                  </ul>
                )}
              </div>
            )}
          </RailGroup>
        )}

        <RailGroup
          headingId={teamHeadingId}
          title="团队"
          chip={(
            <>
              {teamMembers.automatic && <span className="ccr-group-chip" data-tone="live" title="未指定成员时，可运行的助手自动加入">自动</span>}
              <button
                type="button"
                className="ccr-group-chip"
                data-tone={teamEnabled ? 'live' : undefined}
                aria-label={teamToggleState === 'ready' ? (teamEnabled ? '关闭团队' : '开启团队') : teamToggleState === 'error' ? '重试读取团队状态' : '正在读取团队状态'}
                aria-pressed={teamEnabled}
                aria-busy={teamToggleBusy || teamToggleState === 'loading'}
                title={teamToggleState === 'error' ? '点击重新读取团队状态' : teamEnabled ? '关闭团队' : '开启团队'}
                disabled={!connected || teamToggleState === 'loading' || teamToggleBusy}
                onClick={toggleTeam}
              >
                {teamToggleBusy ? '保存中' : teamToggleState === 'ready' ? (teamEnabled ? '关闭团队' : '开启团队') : teamToggleState === 'error' ? '重试读取' : '读取中'}
              </button>
            </>
          )}
          actions={onOpenTeam || (!hasWork && closeButton) ? (
            <>
              {onOpenTeam && (
                <button
                  type="button"
                  className="ccr-icon-btn"
                  aria-label="团队设置"
                  title="团队设置"
                  onClick={onOpenTeam}
                >
                  <Settings2 size={14} strokeWidth={1.75} aria-hidden="true" />
                </button>
              )}
              {!hasWork && closeButton}
            </>
          ) : undefined}
        >
          {teamMembers.coordinator && renderMemberRow(teamMembers.coordinator, 'coordinator')}
          {teamMembers.executors.map(instance => renderMemberRow(instance, 'executor'))}
          {!teamMembers.coordinator && teamMembers.executors.length === 0 && (
            <button
              type="button"
              className="ccr-row"
              disabled={!onOpenTeam}
              title="添加成员"
              onClick={onOpenTeam}
            >
              <Plus size={16} strokeWidth={1.75} className="ccr-row-icon" aria-hidden="true" />
              <span className="ccr-row-label">添加成员</span>
            </button>
          )}
        </RailGroup>

        <RailGroup headingId={workspaceHeadingId} title="工作区">
          <div className="ccr-split-row">
            {onOpenFiles ? (
              <button
                type="button"
                className="ccr-row ccr-split-primary"
                title={workspaceTooltip}
                onClick={() => workspaceRow('tree')}
              >
                <Folder size={16} strokeWidth={1.75} className="ccr-row-icon" aria-hidden="true" />
                <span className="ccr-row-label">{workspaceDisplayName}</span>
              </button>
            ) : (
              <div className="ccr-row ccr-row-static ccr-split-primary" title={workspaceTooltip}>
                <Folder size={16} strokeWidth={1.75} className="ccr-row-icon" aria-hidden="true" />
                <span className="ccr-row-label">{workspaceDisplayName}</span>
              </div>
            )}

            <span className="ccr-split-sep" aria-hidden="true" />

            <div className="ccr-split-actions">
              <button
                type="button"
                className="ccr-icon-btn"
                aria-label={fileManager}
                title={fileManager}
                disabled={!connected || busyAction !== null}
                onClick={() => void runWorkspaceAction('reveal')}
              >
                <FolderOpen size={14} strokeWidth={1.75} aria-hidden="true" />
              </button>
              <button
                type="button"
                className="ccr-icon-btn"
                aria-label="编辑器"
                title="编辑器"
                disabled={!connected || busyAction !== null}
                onClick={() => void runWorkspaceAction('editor')}
              >
                <Code2 size={14} strokeWidth={1.75} aria-hidden="true" />
              </button>
              <button
                type="button"
                className="ccr-icon-btn"
                aria-label="终端"
                title="终端"
                disabled={!connected || busyAction !== null}
                onClick={() => void runWorkspaceAction('terminal')}
              >
                <Terminal size={14} strokeWidth={1.75} aria-hidden="true" />
              </button>
            </div>
          </div>

          {repoGit ? (
            <button
              type="button"
              className="ccr-row ccr-git-row"
              disabled={!onOpenFiles}
              title={buildGitChangesTooltip(repoGit, totalGitFiles)}
              onClick={() => workspaceRow('changes')}
            >
              <GitBranch size={16} strokeWidth={1.75} className="ccr-row-icon" aria-hidden="true" />
              <span className="ccr-row-label" title={buildBranchTooltip(repoGit)}>
                {repoGit.detached ? `${repoGit.branch ?? 'HEAD'}（游离）` : repoGit.branch || 'HEAD'}
                {(repoGit.ahead > 0 || repoGit.behind > 0) && (
                  <span className="ccr-git-sync ccr-mono">
                    {repoGit.ahead > 0 && <span>↑{repoGit.ahead}</span>}
                    {repoGit.behind > 0 && <span>↓{repoGit.behind}</span>}
                  </span>
                )}
              </span>
              {totalGitFiles > 0 ? (
                <span className="ccr-git-counts ccr-mono">
                  {gitPositiveCount > 0 && (
                    <span className="ccr-diff-added" title={gitPositiveLabel}>+{gitPositiveCount}</span>
                  )}
                  <span className="ccr-diff-files">
                    {totalGitFiles}
                    {repoGit.truncated ? '+' : ''} 个未提交
                  </span>
                </span>
              ) : (
                <span className="ccr-row-meta">干净</span>
              )}
            </button>
          ) : onOpenFiles ? (
            <button
              type="button"
              className="ccr-row"
              title="快照时间线"
              onClick={() => workspaceRow('changes')}
            >
              <Clock size={16} strokeWidth={1.75} className="ccr-row-icon" aria-hidden="true" />
              <span className="ccr-row-label">快照时间线</span>
              <ChevronRight size={14} strokeWidth={1.75} className="ccr-chevron" aria-hidden="true" />
            </button>
          ) : null}

          {actionError && (
            <p className="ccr-inline-error" role="alert">{actionError}</p>
          )}
        </RailGroup>
      </div>
    </aside>
  );
}

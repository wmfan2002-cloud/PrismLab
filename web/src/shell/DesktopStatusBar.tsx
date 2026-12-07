import { useEffect, useId, useMemo, useRef, useState, type JSX, type KeyboardEvent } from 'react';
import {
  AlertCircle,
  AlertTriangle,
  ArrowLeftRight,
  Bell,
  Check,
  CheckCheck,
  ChevronRight,
  ChevronUp,
  Code2,
  Coffee,
  Copy,
  FolderOpen,
  GitBranch,
  Info,
  Minus,
  Pin,
  Plus,
  RefreshCw,
  RotateCcw,
  Terminal,
  Trash2,
} from 'lucide-react';
import { displayPath } from '../chat/labels';
import { shortenPath, splitPathTail } from '../chat/paths';
import { requestWorkspaceLayout } from '../chat/workspaceLayout';
import { ATTENTION_NOTIFICATION_OPEN, type AttentionNotificationTarget } from '../conversations/useAttentionNotices';
import { useLabServiceEnded } from '../labActivity';
import {
  UI_ZOOM_DEFAULT,
  UI_ZOOM_MAX,
  UI_ZOOM_MIN,
  UI_ZOOM_STEP,
  clampUiZoom,
  resetUiZoom,
  stepUiZoom,
  updateAppPreferences,
  useAppPreferences,
} from '../settings/preferences';
import { Hint, publishToast } from '../ui';
import {
  clearToastHistory,
  markAllToastsRead,
  markToastRead,
  useToastHistory,
  type ToastHistoryItem,
} from '../ui/ToastHost';
import {
  useStatusBarMetrics,
  type GitStatusSnapshot,
  type KeepAwakeMode,
  type StatusBarMetrics,
} from './statusBarContext';

const COMPACT_WIDTH_PX = 960;
const ZOOM_PRESETS = [0.8, 0.9, 1.0, 1.1, 1.2, 1.3, 1.5] as const;
type NoticeFilter = 'all' | 'attention' | 'error';

export type DesktopStatusBarProps = {
  /** Optional overrides merged on top of reactive `useStatusBarMetrics()` values. */
  metrics?: Partial<StatusBarMetrics>;
  /** Reveal current workspace in the native file manager. */
  onRevealWorkspace?: () => void | Promise<void>;
  /** Open current workspace in a native terminal outside Lab's job object. */
  onOpenTerminal?: () => void | Promise<void>;
  /** Open current workspace in an installed code editor. */
  onOpenEditor?: () => void | Promise<void>;
  /** Copy current workspace path (defaults to navigator.clipboard + toast). */
  onCopyWorkspacePath?: (workspacePath: string) => void | Promise<void>;
  /** Switch active project / open project switcher. */
  onSwitchProject?: () => void;
  /** Open the Read-Only Git Inspector panel for the current workspace. */
  onOpenGit?: () => void;
  /** Manually re-query read-only Git status for the current workspace. */
  onRefreshGitStatus?: () => void | Promise<void>;
  /** Jump to the right-side Tasks tab (defaults to `requestWorkspaceLayout('tasks')`). */
  onOpenTasks?: () => void;
  /** Disable the Tasks activity pill (prevents fallback layout requests while locked or outside a project). */
  tasksDisabled?: boolean;
  /** Open the Monitor view for live usage and process telemetry. */
  onOpenMonitor?: () => void;
  /** Cycle desktop Keep-Awake mode ('off' -> 'auto' -> 'on' -> 'off'). */
  onCycleKeepAwake?: (next: KeepAwakeMode) => void | Promise<void>;
  /** Toggle desktop Always-on-Top window pin. */
  onToggleAlwaysOnTop?: (next: boolean) => void | Promise<void>;
  /** Open the Keyboard Shortcut Cheatsheet (`Ctrl+/` / `⌘/`). */
  onOpenShortcuts?: () => void;
  /** Optional click handler on the connection status pill (e.g. open reconnect modal). */
  onConnectionClick?: () => void;
  /** Optional click handler when a notification history entry with navigation target is activated. */
  onNavigateNotice?: (item: ToastHistoryItem) => void;
};

const NEXT_KEEP_AWAKE: Record<KeepAwakeMode, KeepAwakeMode> = {
  off: 'auto',
  auto: 'on',
  on: 'off',
};

const KEEP_AWAKE_SHORT: Record<KeepAwakeMode, string> = {
  off: '休眠',
  auto: '运行防休眠',
  on: '常亮',
};

const KEEP_AWAKE_DETAIL: Record<KeepAwakeMode, string> = {
  off: '已关闭',
  auto: '运行中防休眠',
  on: '常亮防休眠',
};

function formatCompactTokens(tokens: number): string {
  if (!Number.isFinite(tokens) || tokens <= 0) return '0';
  if (tokens >= 1_000_000) {
    const fixed = tokens >= 10_000_000 ? 1 : 2;
    return `${(tokens / 1_000_000).toFixed(fixed).replace(/\.?0+$/, '')}M`;
  }
  if (tokens >= 1_000) {
    const fixed = tokens >= 100_000 ? 0 : 1;
    return `${(tokens / 1_000).toFixed(fixed).replace(/\.0$/, '')}k`;
  }
  return String(Math.round(tokens));
}

function formatCompactCost(usd: number): string {
  if (!Number.isFinite(usd) || usd <= 0) return '$0.00';
  if (usd < 0.01) return `$${usd.toFixed(4)}`;
  if (usd < 100) return `$${usd.toFixed(2)}`;
  return `$${usd.toFixed(1)}`;
}

function gitStatusTooltip(
  git: Extract<GitStatusSnapshot, { is_git_repo: true }>,
): string {
  const parts: string[] = [];
  const head = git.detached
    ? `HEAD (${git.branch ?? 'HEAD'})`
    : `分支 ${git.branch ?? 'HEAD'}`;
  parts.push(head);
  if (git.dirty_count > 0) {
    const detail: string[] = [];
    if (git.staged_count > 0) detail.push(`${git.staged_count} 暂存`);
    if (git.untracked_count > 0) detail.push(`${git.untracked_count} 未跟踪`);
    parts.push(
      detail.length > 0
        ? `${git.dirty_count} 处变更（${detail.join(' · ')}）`
        : `${git.dirty_count} 处变更`,
    );
  } else {
    parts.push('无变更');
  }
  if (git.ahead > 0) parts.push(`领先 ${git.ahead}`);
  if (git.behind > 0) parts.push(`落后 ${git.behind}`);
  return parts.join(' · ');
}

function formatRelativeTime(timestamp: number, now: number): string {
  const diffSec = Math.max(0, Math.floor((now - timestamp) / 1000));
  if (diffSec < 45) return '刚刚';
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return `${diffMin} 分钟前`;
  const diffHr = Math.floor(diffMin / 60);
  if (diffHr < 24) return `${diffHr} 小时前`;
  const diffDay = Math.floor(diffHr / 24);
  if (diffDay < 7) return `${diffDay} 天前`;
  const date = new Date(timestamp);
  return `${date.getMonth() + 1}/${date.getDate()}`;
}

function isAttentionNotice(item: ToastHistoryItem): boolean {
  return (
    item.tone === 'warning' ||
    item.tone === 'error' ||
    Boolean(item.taskId || item.conversationId)
  );
}

function hasNoticeLink(item: ToastHistoryItem): boolean {
  return Boolean(item.conversationId || item.taskId || item.projectId);
}

function workspaceDisplayName(workspacePath: string | null, projectName: string | null): string {
  if (workspacePath) {
    const { tail } = splitPathTail(workspacePath);
    if (tail) return tail;
  }
  return projectName?.trim() || '工作区';
}

function moveMenuFocus(container: HTMLElement | null, key: string): boolean {
  if (!container) return false;
  const items = [
    ...container.querySelectorAll<HTMLButtonElement>('button:not(:disabled)'),
  ];
  if (!items.length) return false;
  const index = items.indexOf(document.activeElement as HTMLButtonElement);
  let target = -1;
  if (key === 'ArrowDown') target = index < 0 ? 0 : (index + 1) % items.length;
  else if (key === 'ArrowUp') target = index < 0 ? items.length - 1 : (index - 1 + items.length) % items.length;
  else if (key === 'Home') target = 0;
  else if (key === 'End') target = items.length - 1;
  if (target < 0) return false;
  items[target].focus();
  return true;
}

/**
 * Studio-grade 28px bottom desktop status bar.
 * Collapses verbose text labels cleanly below 960px via ResizeObserver (`data-compact="true"`)
 * and hides automatically on narrow mobile viewports (`< 720px`).
 */
export default function DesktopStatusBar({
  metrics: overrides,
  onRevealWorkspace,
  onOpenTerminal,
  onOpenEditor,
  onCopyWorkspacePath,
  onSwitchProject,
  onOpenGit,
  onRefreshGitStatus,
  onOpenTasks,
  tasksDisabled = false,
  onOpenMonitor,
  onCycleKeepAwake,
  onToggleAlwaysOnTop,
  onOpenShortcuts: _onOpenShortcuts,
  onConnectionClick,
  onNavigateNotice,
}: DesktopStatusBarProps): JSX.Element {
  const storeMetrics = useStatusBarMetrics();
  const { preferences } = useAppPreferences();
  const serviceEnded = useLabServiceEnded();
  const toastHistory = useToastHistory();

  const metrics = useMemo<StatusBarMetrics>(
    () => ({
      ...storeMetrics,
      uiZoom: preferences.uiZoom ?? storeMetrics.uiZoom,
      ...overrides,
    }),
    [storeMetrics, preferences.uiZoom, overrides],
  );

  const barRef = useRef<HTMLElement>(null);
  const workspaceRootRef = useRef<HTMLDivElement>(null);
  const workspaceTriggerRef = useRef<HTMLButtonElement>(null);
  const workspacePopoverRef = useRef<HTMLDivElement>(null);
  const zoomRootRef = useRef<HTMLDivElement>(null);
  const zoomTriggerRef = useRef<HTMLButtonElement>(null);
  const zoomPopoverRef = useRef<HTMLDivElement>(null);
  const noticeRootRef = useRef<HTMLDivElement>(null);
  const noticeTriggerRef = useRef<HTMLButtonElement>(null);
  const noticePopoverRef = useRef<HTMLDivElement>(null);

  const workspaceMenuId = useId();
  const zoomMenuId = useId();
  const noticeMenuId = useId();

  const [compact, setCompact] = useState(false);
  const [workspaceMenuOpen, setWorkspaceMenuOpen] = useState(false);
  const [zoomMenuOpen, setZoomMenuOpen] = useState(false);
  const [noticeMenuOpen, setNoticeMenuOpen] = useState(false);
  const [noticeFilter, setNoticeFilter] = useState<NoticeFilter>('all');
  const [noticeClock, setNoticeClock] = useState(() => Date.now());
  const [refreshingGit, setRefreshingGit] = useState(false);

  // Observe bar width to flip compact mode cleanly below 960px.
  useEffect(() => {
    const element = barRef.current;
    if (!element) return;
    const sync = (width: number) => {
      if (width > 0) setCompact(width < COMPACT_WIDTH_PX);
    };
    sync(element.getBoundingClientRect().width);
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(entries => {
      for (const entry of entries) {
        sync(entry.contentRect.width);
      }
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  // Dismiss workspace popover on outside pointer interaction.
  useEffect(() => {
    if (!workspaceMenuOpen) return;
    const first = workspacePopoverRef.current?.querySelector<HTMLButtonElement>(
      'button:not(:disabled)',
    );
    first?.focus({ preventScroll: true });
    const onPointerDown = (event: PointerEvent) => {
      if (!workspaceRootRef.current?.contains(event.target as Node)) {
        setWorkspaceMenuOpen(false);
      }
    };
    document.addEventListener('pointerdown', onPointerDown);
    return () => document.removeEventListener('pointerdown', onPointerDown);
  }, [workspaceMenuOpen]);

  // Dismiss zoom popover on outside pointer interaction or Escape & focus first control.
  useEffect(() => {
    if (!zoomMenuOpen) return;
    const first = zoomPopoverRef.current?.querySelector<HTMLButtonElement>('button:not(:disabled)');
    first?.focus({ preventScroll: true });
    const onPointerDown = (event: PointerEvent) => {
      if (!zoomRootRef.current?.contains(event.target as Node)) {
        setZoomMenuOpen(false);
      }
    };
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === 'Escape' && !event.isComposing) {
        event.preventDefault();
        event.stopPropagation();
        setZoomMenuOpen(false);
        zoomTriggerRef.current?.focus({ preventScroll: true });
      }
    };
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown, true);
    };
  }, [zoomMenuOpen]);

  // Dismiss notification history popover on outside pointer interaction or Escape & refresh relative timestamps.
  useEffect(() => {
    if (!noticeMenuOpen) return;
    const first = noticePopoverRef.current?.querySelector<HTMLButtonElement>('button:not(:disabled)');
    first?.focus({ preventScroll: true });
    let timer: number | undefined;
    const clearClock = () => {
      if (timer !== undefined) {
        window.clearInterval(timer);
        timer = undefined;
      }
    };
    const startClock = () => {
      clearClock();
      if (document.visibilityState === 'hidden' || document.hidden) return;
      setNoticeClock(Date.now());
      timer = window.setInterval(() => {
        if (document.visibilityState !== 'hidden' && !document.hidden) {
          setNoticeClock(Date.now());
        }
      }, 30_000);
    };
    const onVisibilityChange = () => {
      if (document.visibilityState === 'hidden' || document.hidden) clearClock();
      else startClock();
    };
    startClock();
    const onPointerDown = (event: PointerEvent) => {
      if (!noticeRootRef.current?.contains(event.target as Node)) {
        setNoticeMenuOpen(false);
      }
    };
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === 'Escape' && !event.isComposing) {
        event.preventDefault();
        event.stopPropagation();
        setNoticeMenuOpen(false);
        noticeTriggerRef.current?.focus({ preventScroll: true });
      }
    };
    document.addEventListener('visibilitychange', onVisibilityChange);
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      clearClock();
      document.removeEventListener('visibilitychange', onVisibilityChange);
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown, true);
    };
  }, [noticeMenuOpen]);

  // Connection state presentation
  const connectionVisual: { tone: 'online' | 'connecting' | 'offline'; label: string; hint: string } =
    serviceEnded
      ? { tone: 'offline', label: '离线', hint: '后台已结束' }
      : metrics.connectionState === 'connected'
        ? { tone: 'online', label: '在线', hint: '已连接' }
        : metrics.connectionState === 'connecting'
          ? { tone: 'connecting', label: '重连中', hint: '连接中' }
          : { tone: 'offline', label: '离线', hint: '连接断开，重新连接' };

  const barTone: 'danger' | 'warn' | undefined =
    connectionVisual.tone === 'offline' || metrics.attentionFailures > 0
      ? 'danger'
      : connectionVisual.tone === 'connecting' || metrics.pendingCount > 0
        ? 'warn'
        : undefined;

  const fullWorkspacePath = metrics.workspacePath ? displayPath(metrics.workspacePath) : null;
  const folderName = workspaceDisplayName(metrics.workspacePath, metrics.projectName);
  const hasWorkspace = Boolean(metrics.workspacePath || metrics.projectName);

  const git = metrics.gitStatus?.is_git_repo ? metrics.gitStatus : null;
  const hasActivity =
    metrics.activeAgents > 0 || metrics.pendingCount > 0 || metrics.attentionFailures > 0;
  const hasUsage = metrics.totalTokens > 0 || metrics.reportedCostUsd > 0;

  const unreadNotices = useMemo(
    () => toastHistory.filter(item => !item.read),
    [toastHistory],
  );
  const unreadCount = unreadNotices.length;
  const unreadTone: 'danger' | 'warn' | 'info' | undefined = unreadCount > 0
    ? unreadNotices.some(item => item.tone === 'error')
      ? 'danger'
      : unreadNotices.some(item => item.tone === 'warning')
        ? 'warn'
        : 'info'
    : undefined;

  const attentionNoticeCount = useMemo(
    () => toastHistory.filter(isAttentionNotice).length,
    [toastHistory],
  );
  const errorNoticeCount = useMemo(
    () => toastHistory.filter(item => item.tone === 'error').length,
    [toastHistory],
  );
  const filteredNotices = useMemo(() => {
    if (noticeFilter === 'error') return toastHistory.filter(item => item.tone === 'error');
    if (noticeFilter === 'attention') return toastHistory.filter(isAttentionNotice);
    return toastHistory;
  }, [toastHistory, noticeFilter]);

  const normalizedZoom = clampUiZoom(metrics.uiZoom);
  const zoomPercent = Math.round(normalizedZoom * 100);
  const isZoomed = Math.abs(normalizedZoom - UI_ZOOM_DEFAULT) > 0.001;

  function closeWorkspaceMenu(restoreFocus = false) {
    setWorkspaceMenuOpen(false);
    if (restoreFocus) workspaceTriggerRef.current?.focus();
  }

  function closeZoomMenu(restoreFocus = false) {
    setZoomMenuOpen(false);
    if (restoreFocus) zoomTriggerRef.current?.focus();
  }

  function closeNoticeMenu(restoreFocus = false) {
    setNoticeMenuOpen(false);
    if (restoreFocus) noticeTriggerRef.current?.focus();
  }

  function handleWorkspaceMenuKeys(event: KeyboardEvent<HTMLDivElement>) {
    if (!workspaceMenuOpen) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      closeWorkspaceMenu(true);
      return;
    }
    if (moveMenuFocus(workspacePopoverRef.current, event.key)) {
      event.preventDefault();
    }
  }

  function handleZoomMenuKeys(event: KeyboardEvent<HTMLDivElement>) {
    if (!zoomMenuOpen) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      closeZoomMenu(true);
      return;
    }
    if (moveMenuFocus(zoomPopoverRef.current, event.key)) {
      event.preventDefault();
    }
  }

  function handleNoticeMenuKeys(event: KeyboardEvent<HTMLDivElement>) {
    if (!noticeMenuOpen) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      closeNoticeMenu(true);
    }
  }

  function handleActivateNotice(item: ToastHistoryItem) {
    markToastRead(item.id);
    if (!hasNoticeLink(item)) return;
    closeNoticeMenu(false);
    if (onNavigateNotice) {
      onNavigateNotice(item);
      return;
    }
    const targetProjectId = item.projectId ?? metrics.projectId;
    if (targetProjectId && item.conversationId && typeof window !== 'undefined') {
      const detail: AttentionNotificationTarget = {
        projectId: targetProjectId,
        conversationId: item.conversationId,
        category: item.tone === 'error' ? 'failures' : item.tone === 'warning' ? 'attention' : 'completion',
        ...(item.taskId ? { taskId: item.taskId } : {}),
      };
      window.dispatchEvent(new CustomEvent<AttentionNotificationTarget>(ATTENTION_NOTIFICATION_OPEN, { detail }));
    }
  }

  async function handleCopyPath() {
    closeWorkspaceMenu(true);
    if (!fullWorkspacePath) return;
    if (onCopyWorkspacePath) {
      await onCopyWorkspacePath(fullWorkspacePath);
      return;
    }
    try {
      await navigator.clipboard.writeText(fullWorkspacePath);
      publishToast({ message: '已复制路径', tone: 'success', durationMs: 2600 });
    } catch {
      publishToast({ message: '复制失败，请重试', tone: 'error' });
    }
  }

  async function handleRefreshGit() {
    if (!onRefreshGitStatus || refreshingGit) return;
    setRefreshingGit(true);
    try {
      await onRefreshGitStatus();
    } finally {
      setRefreshingGit(false);
    }
  }

  function handleOpenTasks() {
    if (tasksDisabled) return;
    if (onOpenTasks) {
      onOpenTasks();
    } else {
      requestWorkspaceLayout('tasks');
    }
  }

  function handleCycleKeepAwake() {
    if (!onCycleKeepAwake) return;
    void onCycleKeepAwake(NEXT_KEEP_AWAKE[metrics.keepAwakeMode]);
  }

  const activityTooltipParts: string[] = [];
  if (metrics.activeAgents > 0) activityTooltipParts.push(`${metrics.activeAgents} 运行中`);
  if (metrics.pendingCount > 0) activityTooltipParts.push(`${metrics.pendingCount} 待处理`);
  if (metrics.attentionFailures > 0) activityTooltipParts.push(`${metrics.attentionFailures} 异常`);
  const activityTooltip = activityTooltipParts.join(' · ');

  const usageSummary = [
    metrics.totalTokens > 0 ? formatCompactTokens(metrics.totalTokens) : null,
    metrics.reportedCostUsd > 0 ? formatCompactCost(metrics.reportedCostUsd) : null,
  ]
    .filter(Boolean)
    .join(' · ');

  const usageTooltipParts: string[] = [];
  if (metrics.totalTokens > 0) {
    usageTooltipParts.push(`${Math.round(metrics.totalTokens).toLocaleString('zh-CN')} tokens`);
  }
  if (metrics.reportedCostUsd > 0) {
    usageTooltipParts.push(`$${metrics.reportedCostUsd.toFixed(4)}`);
  }

  const noticeBellHint = unreadCount > 0
    ? `通知记录（${unreadCount} 条未读）`
    : toastHistory.length > 0
      ? `通知记录（共 ${toastHistory.length} 条）`
      : '通知记录';

  return (
    <footer
      ref={barRef}
      className="desktop-status-bar"
      aria-label="工作台状态栏"
      data-compact={compact ? 'true' : undefined}
      data-tone={barTone}
    >
      <div className="status-bar-cluster status-bar-left">
        {/* Connection indicator */}
        <Hint label={connectionVisual.hint} side="top">
          {onConnectionClick ? (
            <button
              type="button"
              className={`status-bar-btn status-bar-connection is-${connectionVisual.tone}`}
              aria-label={`连接状态：${connectionVisual.label}`}
              onClick={onConnectionClick}
            >
              <span className={`status-bar-dot is-${connectionVisual.tone}`} aria-hidden />
              <span className="status-bar-label">{connectionVisual.label}</span>
            </button>
          ) : (
            <span
              className={`status-bar-pill status-bar-connection is-${connectionVisual.tone}`}
              role="status"
              aria-label={`连接状态：${connectionVisual.label}`}
            >
              <span className={`status-bar-dot is-${connectionVisual.tone}`} aria-hidden />
              <span className="status-bar-label">{connectionVisual.label}</span>
            </span>
          )}
        </Hint>

        {/* Active Workspace button + quick action popover */}
        {hasWorkspace && (
          <>
            <span className="status-bar-sep" aria-hidden />
            <div
              ref={workspaceRootRef}
              className="status-bar-anchor"
              onKeyDown={handleWorkspaceMenuKeys}
            >
              <Hint
                label={fullWorkspacePath ? `工作区：${fullWorkspacePath}` : `工作区：${folderName}`}
                side="top"
              >
                <button
                  ref={workspaceTriggerRef}
                  type="button"
                  className="status-bar-btn status-bar-workspace"
                  aria-expanded={workspaceMenuOpen}
                  aria-controls={workspaceMenuOpen ? workspaceMenuId : undefined}
                  aria-haspopup="menu"
                  onClick={() => {
                    setZoomMenuOpen(false);
                    setNoticeMenuOpen(false);
                    setWorkspaceMenuOpen(open => !open);
                  }}
                >
                  <FolderOpen size={12} strokeWidth={1.75} aria-hidden />
                  <span className="status-bar-truncate">{folderName}</span>
                  <ChevronUp size={12} strokeWidth={1.75} className="status-bar-chevron" aria-hidden />
                </button>
              </Hint>

              {workspaceMenuOpen && (
                <div
                  ref={workspacePopoverRef}
                  id={workspaceMenuId}
                  className="menu status-bar-popover"
                  role="menu"
                  aria-label="工作区操作"
                >
                  <div className="status-bar-popover-header">
                    <strong className="status-bar-popover-title">
                      {metrics.projectName || folderName}
                    </strong>
                    {fullWorkspacePath && (
                      <span className="status-bar-popover-path mono" title={fullWorkspacePath}>
                        {shortenPath(fullWorkspacePath, 42)}
                      </span>
                    )}
                  </div>
                  <hr className="menu-separator" />
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item status-bar-menu-item"
                    disabled={!onRevealWorkspace || !metrics.workspacePath}
                    onClick={() => {
                      closeWorkspaceMenu(true);
                      void onRevealWorkspace?.();
                    }}
                  >
                    <FolderOpen size={14} strokeWidth={1.75} aria-hidden />
                    <span>打开目录</span>
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item status-bar-menu-item"
                    disabled={!onOpenTerminal || !metrics.workspacePath}
                    onClick={() => {
                      closeWorkspaceMenu(true);
                      void onOpenTerminal?.();
                    }}
                  >
                    <Terminal size={14} strokeWidth={1.75} aria-hidden />
                    <span>打开终端</span>
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item status-bar-menu-item"
                    disabled={!onOpenEditor || !metrics.workspacePath}
                    onClick={() => {
                      closeWorkspaceMenu(true);
                      void onOpenEditor?.();
                    }}
                  >
                    <Code2 size={14} strokeWidth={1.75} aria-hidden />
                    <span>打开编辑器</span>
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item status-bar-menu-item"
                    disabled={!fullWorkspacePath}
                    onClick={() => {
                      void handleCopyPath();
                    }}
                  >
                    <Copy size={14} strokeWidth={1.75} aria-hidden />
                    <span>复制路径</span>
                  </button>
                  <hr className="menu-separator" />
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item status-bar-menu-item"
                    disabled={!onSwitchProject}
                    onClick={() => {
                      closeWorkspaceMenu(true);
                      onSwitchProject?.();
                    }}
                  >
                    <ArrowLeftRight size={14} strokeWidth={1.75} aria-hidden />
                    <span>切换项目</span>
                  </button>
                </div>
              )}
            </div>
          </>
        )}

        {/* Git Branch & Dirty Badge — rendered ONLY when workspace is a Git repository */}
        {git && (
          <div className="status-bar-git-group">
            <Hint label={gitStatusTooltip(git)} side="top">
              <button
                type="button"
                className="status-bar-btn status-bar-git"
                aria-label={gitStatusTooltip(git)}
                aria-busy={refreshingGit || undefined}
                disabled={(!onOpenGit && !onRefreshGitStatus) || (!onOpenGit && refreshingGit)}
                onClick={event => {
                  if (onOpenGit && !(event.shiftKey && onRefreshGitStatus)) {
                    onOpenGit();
                    return;
                  }
                  void handleRefreshGit();
                }}
              >
                <GitBranch
                  size={12}
                  strokeWidth={1.75}
                  className={refreshingGit ? 'status-bar-git-refreshing' : undefined}
                  aria-hidden
                />
                <span className="status-bar-truncate status-bar-git-branch">
                  {git.detached ? `@${git.branch ?? 'HEAD'}` : (git.branch ?? 'HEAD')}
                </span>
                {git.dirty_count > 0 && (
                  <span className="status-bar-git-dirty tabular-nums">• {git.dirty_count}</span>
                )}
                {(git.ahead > 0 || git.behind > 0) && (
                  <span className="status-bar-git-sync tabular-nums">
                    {git.ahead > 0 ? `↑${git.ahead}` : ''}
                    {git.ahead > 0 && git.behind > 0 ? ' ' : ''}
                    {git.behind > 0 ? `↓${git.behind}` : ''}
                  </span>
                )}
              </button>
            </Hint>
            {onOpenGit && onRefreshGitStatus && (
              <Hint label="刷新 Git 状态" side="top">
                <button
                  type="button"
                  className="status-bar-btn status-bar-git-refresh-btn"
                  aria-label="刷新 Git 状态"
                  aria-busy={refreshingGit || undefined}
                  disabled={refreshingGit}
                  onClick={() => {
                    void handleRefreshGit();
                  }}
                >
                  <RefreshCw
                    size={12}
                    strokeWidth={1.75}
                    className={refreshingGit ? 'status-bar-git-refreshing' : undefined}
                    aria-hidden
                  />
                </button>
              </Hint>
            )}
          </div>
        )}

        {/* Active Agents / Pending / Attention Pill -> jumps to right-side Tasks tab */}
        {hasActivity && (
          <>
            <span className="status-bar-sep" aria-hidden />
            <Hint label={activityTooltip} side="top">
              <button
                type="button"
                className="status-bar-btn status-bar-activity tabular-nums"
                aria-label={activityTooltip}
                disabled={tasksDisabled}
                onClick={handleOpenTasks}
              >
                {metrics.activeAgents > 0 && (
                  <span className="status-bar-metric is-live tabular-nums">
                    <span className="status-bar-dot is-live" aria-hidden />
                    <span>{metrics.activeAgents}</span>
                    <span className="status-bar-label"> 运行中</span>
                  </span>
                )}
                {metrics.pendingCount > 0 && (
                  <span className="status-bar-metric is-pending tabular-nums">
                    <span className="status-bar-dot is-pending" aria-hidden />
                    <span>{metrics.pendingCount}</span>
                    <span className="status-bar-label"> 待处理</span>
                  </span>
                )}
                {metrics.attentionFailures > 0 && (
                  <span className="status-bar-metric is-failure tabular-nums">
                    <span className="status-bar-dot is-failure" aria-hidden />
                    <span>{metrics.attentionFailures}</span>
                    <span className="status-bar-label"> 异常</span>
                  </span>
                )}
              </button>
            </Hint>
          </>
        )}
      </div>

      <div className="status-bar-cluster status-bar-right">
        {/* Live Token / Cost Mini-Pill — shown only when > 0 */}
        {hasUsage && (
          <>
            <Hint label={usageTooltipParts.join(' · ')} side="top">
              {onOpenMonitor ? (
                <button
                  type="button"
                  className="status-bar-btn status-bar-usage tabular-nums"
                  aria-label={usageTooltipParts.join(' · ')}
                  onClick={onOpenMonitor}
                >
                  <span>{usageSummary}</span>
                </button>
              ) : (
                <span
                  className="status-bar-pill status-bar-usage tabular-nums"
                  aria-label={usageTooltipParts.join(' · ')}
                >
                  <span>{usageSummary}</span>
                </span>
              )}
            </Hint>
            <span className="status-bar-sep" aria-hidden />
          </>
        )}

        {/* Active Keep-Awake status badge — shown ONLY when desktop capability is active (configure in Settings) */}
        {metrics.keepAwakeAvailable && metrics.keepAwakeMode !== 'off' && (
          <Hint label={`防休眠：${KEEP_AWAKE_DETAIL[metrics.keepAwakeMode]}`} side="top">
            <button
              type="button"
              className="status-bar-btn status-bar-awake"
              data-awake={metrics.keepAwakeMode}
              aria-pressed={true}
              aria-label={`防休眠：${KEEP_AWAKE_DETAIL[metrics.keepAwakeMode]}`}
              disabled={!onCycleKeepAwake}
              onClick={handleCycleKeepAwake}
            >
              <Coffee size={12} strokeWidth={1.75} aria-hidden />
              <span className="status-bar-label">{KEEP_AWAKE_SHORT[metrics.keepAwakeMode]}</span>
            </button>
          </Hint>
        )}

        {/* Active Always-on-Top status badge — shown ONLY when window is pinned (configure in Settings) */}
        {metrics.pinAvailable && metrics.alwaysOnTop && (
          <Hint label="窗口置顶" side="top">
            <button
              type="button"
              className="status-bar-btn status-bar-pin"
              data-active="true"
              aria-pressed={true}
              aria-label="取消窗口置顶"
              disabled={!onToggleAlwaysOnTop}
              onClick={() => {
                void onToggleAlwaysOnTop?.(false);
              }}
            >
              <Pin size={12} strokeWidth={1.75} aria-hidden />
              <span className="status-bar-label">置顶</span>
            </button>
          </Hint>
        )}

        {((metrics.keepAwakeAvailable && metrics.keepAwakeMode !== 'off') || (metrics.pinAvailable && metrics.alwaysOnTop)) && (
          <span className="status-bar-sep" aria-hidden />
        )}

        {/* UI Zoom indicator — shown ONLY when zoomed away from 100% (configure in Settings or Ctrl+=/−/0) */}
        {isZoomed && (
        <div ref={zoomRootRef} className="status-bar-anchor" onKeyDown={handleZoomMenuKeys}>
          <Hint
            label={`界面缩放 ${zoomPercent}%`}
            side="top"
          >
            <button
              ref={zoomTriggerRef}
              type="button"
              className="status-bar-btn status-bar-zoom tabular-nums"
              data-zoomed="true"
              aria-expanded={zoomMenuOpen}
              aria-controls={zoomMenuOpen ? zoomMenuId : undefined}
              aria-haspopup="menu"
              aria-label={`界面缩放 ${zoomPercent}%`}
              onClick={event => {
                if (event.altKey) {
                  resetUiZoom();
                  setZoomMenuOpen(false);
                  return;
                }
                setWorkspaceMenuOpen(false);
                setNoticeMenuOpen(false);
                setZoomMenuOpen(open => !open);
              }}
              onDoubleClick={() => {
                resetUiZoom();
                setZoomMenuOpen(false);
              }}
            >
              <span>{zoomPercent}%</span>
            </button>
          </Hint>

          {zoomMenuOpen && (
            <div
              ref={zoomPopoverRef}
              id={zoomMenuId}
              className="menu status-bar-popover align-right status-bar-zoom-popover"
              role="menu"
              aria-label="界面缩放调节"
            >
              <div className="status-bar-zoom-controls">
                <button
                  type="button"
                  className="status-bar-zoom-step"
                  aria-label="缩小界面"
                  disabled={normalizedZoom <= UI_ZOOM_MIN}
                  onClick={() => stepUiZoom(-UI_ZOOM_STEP)}
                >
                  <Minus size={16} strokeWidth={1.75} aria-hidden />
                </button>
                <button
                  type="button"
                  className="status-bar-zoom-reset tabular-nums"
                  aria-label="重置为 100%"
                  disabled={!isZoomed}
                  onClick={() => {
                    resetUiZoom();
                    closeZoomMenu(true);
                  }}
                >
                  <RotateCcw size={12} strokeWidth={1.75} aria-hidden />
                  <span>{zoomPercent}%</span>
                </button>
                <button
                  type="button"
                  className="status-bar-zoom-step"
                  aria-label="放大界面"
                  disabled={normalizedZoom >= UI_ZOOM_MAX}
                  onClick={() => stepUiZoom(UI_ZOOM_STEP)}
                >
                  <Plus size={16} strokeWidth={1.75} aria-hidden />
                </button>
              </div>
              <hr className="menu-separator" />
              <div className="status-bar-zoom-presets" role="group" aria-label="快捷缩放比例">
                {ZOOM_PRESETS.map(preset => {
                  const active = Math.abs(normalizedZoom - preset) < 0.005;
                  const label = `${Math.round(preset * 100)}%`;
                  return (
                    <button
                      key={label}
                      type="button"
                      role="menuitemradio"
                      aria-checked={active}
                      className="status-bar-zoom-preset tabular-nums"
                      onClick={() => {
                        updateAppPreferences({ uiZoom: preset });
                        closeZoomMenu(true);
                      }}
                    >
                      {label}
                    </button>
                  );
                })}
              </div>
            </div>
          )}
        </div>
        )}

        {/* Notification History Bell + upward glass drawer */}
        <div ref={noticeRootRef} className="status-bar-anchor" onKeyDown={handleNoticeMenuKeys}>
          <Hint label={noticeBellHint} side="top">
            <button
              ref={noticeTriggerRef}
              type="button"
              className="status-bar-btn status-bar-icon-pill status-bar-bell"
              aria-label={noticeBellHint}
              aria-expanded={noticeMenuOpen}
              aria-controls={noticeMenuOpen ? noticeMenuId : undefined}
              aria-haspopup="dialog"
              data-unread={unreadCount > 0 ? 'true' : undefined}
              data-unread-tone={unreadTone}
              onClick={() => {
                setWorkspaceMenuOpen(false);
                setZoomMenuOpen(false);
                setNoticeMenuOpen(open => !open);
              }}
            >
              <Bell size={12} strokeWidth={1.75} aria-hidden />
              {unreadCount > 0 && (
                <span className="status-bar-bell-dot" data-tone={unreadTone} aria-hidden />
              )}
            </button>
          </Hint>

          {noticeMenuOpen && (
            <div
              ref={noticePopoverRef}
              id={noticeMenuId}
              className="menu status-bar-popover align-right status-bar-notices-popover"
              role="dialog"
              aria-label="通知记录"
            >
              <div className="status-bar-notices-header">
                <div className="status-bar-notices-title-row">
                  <strong className="status-bar-popover-title">通知记录</strong>
                  {unreadCount > 0 && (
                    <span className="status-bar-notices-badge tabular-nums">{unreadCount} 未读</span>
                  )}
                </div>
                <div className="status-bar-notices-actions">
                  <button
                    type="button"
                    className="status-bar-notices-action"
                    disabled={unreadCount === 0}
                    onClick={() => markAllToastsRead()}
                  >
                    <CheckCheck size={12} strokeWidth={1.75} aria-hidden />
                    <span>全部已读</span>
                  </button>
                  <button
                    type="button"
                    className="status-bar-notices-action"
                    disabled={toastHistory.length === 0}
                    onClick={() => clearToastHistory()}
                  >
                    <Trash2 size={12} strokeWidth={1.75} aria-hidden />
                    <span>清空</span>
                  </button>
                </div>
              </div>

              <div className="status-bar-notices-filters" role="tablist" aria-label="筛选通知">
                <button
                  type="button"
                  role="tab"
                  className="status-bar-notices-filter"
                  aria-selected={noticeFilter === 'all'}
                  onClick={() => setNoticeFilter('all')}
                >
                  <span>全部</span>
                  {toastHistory.length > 0 && (
                    <span className="status-bar-notices-filter-count tabular-nums">{toastHistory.length}</span>
                  )}
                </button>
                <button
                  type="button"
                  role="tab"
                  className="status-bar-notices-filter"
                  aria-selected={noticeFilter === 'attention'}
                  onClick={() => setNoticeFilter('attention')}
                >
                  <span>需关注</span>
                  {attentionNoticeCount > 0 && (
                    <span className="status-bar-notices-filter-count tabular-nums">{attentionNoticeCount}</span>
                  )}
                </button>
                <button
                  type="button"
                  role="tab"
                  className="status-bar-notices-filter"
                  aria-selected={noticeFilter === 'error'}
                  onClick={() => setNoticeFilter('error')}
                >
                  <span>错误</span>
                  {errorNoticeCount > 0 && (
                    <span className="status-bar-notices-filter-count tabular-nums">{errorNoticeCount}</span>
                  )}
                </button>
              </div>

              <div className="status-bar-notices-list" role="region" aria-label="通知列表">
                {filteredNotices.length === 0 ? (
                  <p className="status-bar-notices-empty">
                    {toastHistory.length === 0 ? '暂无通知记录' : '当前筛选下暂无通知'}
                  </p>
                ) : (
                  filteredNotices.map(item => {
                    const navigable = hasNoticeLink(item);
                    return (
                      <button
                        key={item.id}
                        type="button"
                        className="status-bar-notice-item"
                        data-tone={item.tone}
                        data-read={item.read ? 'true' : 'false'}
                        data-navigable={navigable ? 'true' : undefined}
                        onClick={() => handleActivateNotice(item)}
                      >
                        <span className="status-bar-notice-icon" data-tone={item.tone} aria-hidden>
                          {item.tone === 'error' ? (
                            <AlertCircle size={12} strokeWidth={1.75} />
                          ) : item.tone === 'warning' ? (
                            <AlertTriangle size={12} strokeWidth={1.75} />
                          ) : item.tone === 'success' ? (
                            <Check size={12} strokeWidth={1.75} />
                          ) : (
                            <Info size={12} strokeWidth={1.75} />
                          )}
                        </span>
                        <span className="status-bar-notice-body">
                          <span className="status-bar-notice-msg">{item.message}</span>
                          <span className="status-bar-notice-meta tabular-nums">
                            {formatRelativeTime(item.timestamp, noticeClock)}
                          </span>
                        </span>
                        {!item.read && <span className="status-bar-notice-unread-dot" aria-label="未读" />}
                        {navigable && <ChevronRight size={12} strokeWidth={1.75} className="status-bar-notice-chevron" aria-hidden />}
                      </button>
                    );
                  })
                )}
              </div>
            </div>
          )}
        </div>
      </div>
    </footer>
  );
}

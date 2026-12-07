import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import {
  ArrowLeft,
  BookmarkCheck,
  BookOpen,
  BookOpenText,
  Columns2,
  Columns3,
  Files,
  GitBranch,
  Globe,
  ListChecks,
  Maximize2,
  MessageSquare,
  Minimize2,
  MoreHorizontal,
  PanelRight,
  PanelRightClose,
  PanelRightDashed,
  PenTool,
  RotateCcw,
} from 'lucide-react';
import { Hint, IconButton } from '../ui';
import { useDrawer } from '../useDrawer';
import { NavigationMenu } from '../shell/Navigation';
import { isMac, isPrimaryModifier } from '../search/commands';
import {
  isWorkspaceLayoutAction,
  readPaneMode,
  readWorkspaceLayout,
  savePaneMode,
  saveWorkspaceLayout,
  WORKSPACE_LAYOUT_REQUEST,
  type PaneMode,
  type WorkspaceLayout,
  type WorkspaceLayoutAction,
} from './workspaceLayout';

export { ConversationViewport, EarlierButton, useHistoryAnchor, type EarlierHistory } from './ConversationViewport';
export type { PaneMode } from './workspaceLayout';

const OVERLAY = '(max-width: 1030px)';
const PANEL_WIDTH = 'prismlab:context-width';
const PANEL_RESIZED = 'prismlab:context-resized';
const MIN_PANE_WIDTH = 280;
const MAX_PANE_WIDTH = 1200;
const MIN_CHAT_WIDTH = 340;
const DEFAULT_DOCK_WIDTH = 400;
const PANE_STEP_PX = 20;
export type WorkspaceView = 'tasks' | 'files' | 'diagrams' | 'browser' | 'materials' | 'team' | 'git';

type PaneSize = string;
const PANE_STEPS: readonly { size: PaneSize; width: number }[] = Array.from(
  { length: Math.floor((MAX_PANE_WIDTH - MIN_PANE_WIDTH) / PANE_STEP_PX) + 1 },
  (_, index) => {
    const width = MIN_PANE_WIDTH + index * PANE_STEP_PX;
    return { size: String(width), width };
  },
);

function allowedPaneSteps(maxWidth: number) {
  const allowed = PANE_STEPS.filter(step => step.width <= maxWidth);
  return allowed.length ? allowed : [PANE_STEPS[0]];
}

function snapPaneStep(width: number, maxWidth: number) {
  const allowed = allowedPaneSteps(maxWidth);
  let best = allowed[0];
  let bestDelta = Math.abs(width - best.width);
  for (let index = 1; index < allowed.length; index++) {
    const delta = Math.abs(width - allowed[index].width);
    if (delta < bestDelta) {
      best = allowed[index];
      bestDelta = delta;
    }
  }
  return best;
}

function hasBlockingOverlay() {
  const hasLayout = document.body.getClientRects().length > 0;
  return [...document.querySelectorAll<HTMLElement>('dialog[open], [role="dialog"], [role="menu"]')]
    .some(node => !node.closest('[hidden], [inert]') && (node.getClientRects().length > 0 || (!hasLayout && getComputedStyle(node).display !== 'none')));
}

function isEditableTarget(target: EventTarget | null): boolean {
  const node = target instanceof Element ? target : document.activeElement;
  if (!node) return false;
  if (node instanceof HTMLElement && node.isContentEditable) return true;
  return !!node.closest('input, textarea, select, [contenteditable=""], [contenteditable="true"], [contenteditable="plaintext-only"]');
}

function isStudioToggleShortcut(event: KeyboardEvent): boolean {
  if (event.altKey || event.repeat || event.defaultPrevented || event.isComposing || event.keyCode === 229) return false;
  if (!isPrimaryModifier(event) || !event.shiftKey) return false;
  return event.code === 'Backslash' || event.key === '\\' || event.key === '|';
}

export function useCollaborationSidebar(restoreReading = false) {
  const [open, setOpen] = useState(() => restoreReading && !window.matchMedia(OVERLAY).matches);
  // Resizing changes the presentation, not the reader's open page or an unfinished command.
  return { open, toggle: () => setOpen(value => !value), reveal: () => setOpen(true), close: () => setOpen(false), closeOverlay: () => { if (window.matchMedia(OVERLAY).matches) setOpen(false); } };
}

/**
 * Chat page frame: a crisp 44px desktop (52px mobile) header, the conversation viewport, a composer dock that attaches
 * notices flush above the input, and a single-header 44px right workspace panel with an expand/restore toggle
 * (dock ↔ studio/full) plus full layout modes in the overflow menu and resizable discrete width steps (overlay drawer below 1030px).
 */
export function ChatLayout({
  title,
  subtitle,
  identity,
  status,
  controls,
  menuItems,
  menuDisabled = false,
  executionControls,
  navigationLocked = false,
  summary,
  conversation,
  composer,
  collaboration,
  collaborationOpen,
  onToggleCollaboration,
  pendingLabel,
  onShowPending,
  visible = true,
  material,
  materialFocusRequest = 0,
  sideView = 'collaboration',
  onSideView,
  team,
  materials,
  files,
  diagrams,
  browser,
  gitView,
  onOpenGit,
  diagramBadge,
  browserActive = false,
  workspaceView = 'tasks',
  onWorkspaceView,
  taskCount = 0,
  draftFocusRequest = 0,
  inspector,
  inspectorKey,
  inspectorTitle,
  inspectorBackLabel,
  onInspectorBack,
  readingTitle,
  readingReturnView,
  sidebarOpener,
  navigationControl,
  contextRail,
  contextRailOpen = true,
  onToggleContextRail,
}: {
  title: string; subtitle?: string; status?: ReactNode; controls?: ReactNode; menuItems?: ReactNode; menuDisabled?: boolean;
  summary?: ReactNode; conversation: ReactNode; composer: ReactNode;
  collaboration: ReactNode; collaborationOpen: boolean; onToggleCollaboration: () => void; pendingLabel?: string; visible?: boolean;
  material?: ReactNode; materialFocusRequest?: number; sideView?: 'collaboration' | 'material'; onSideView?: (view: 'collaboration' | 'material') => void;
  team?: ReactNode; materials?: ReactNode; files?: ReactNode; diagrams?: ReactNode; browser?: ReactNode;
  gitView?: ReactNode; onOpenGit?: () => void;
  diagramBadge?: number; browserActive?: boolean;
  workspaceView?: WorkspaceView; onWorkspaceView?: (view: WorkspaceView) => void;
  onShowPending?: () => void;
  identity?: ReactNode; taskCount?: number; teamCount?: number; executionControls?: ReactNode; navigationLocked?: boolean; draftFocusRequest?: number;
  inspector?: ReactNode; inspectorKey?: string | null; inspectorTitle?: string; inspectorBackLabel?: string; onInspectorBack?: () => void;
  readingTitle?: string; readingReturnView?: WorkspaceView;
  sidebarOpener?: HTMLElement | null;
  navigationControl?: ReactNode;
  contextRail?: ReactNode;
  contextRailOpen?: boolean;
  onToggleContextRail?: () => void;
}) {
  const drawer = useDrawer(collaborationOpen && visible, closeSidebar, OVERLAY);
  const taskShortcut = useRef<HTMLButtonElement | null>(null); const returnToTask = useRef(false);
  const setPanelToggleRef = useCallback((node: HTMLButtonElement | null) => {
    taskShortcut.current = node;
    (drawer.trigger as { current: HTMLButtonElement | null }).current = node;
  }, [drawer.trigger]);
  const sidebarTrigger = () => sidebarOpener?.isConnected ? sidebarOpener : returnToTask.current ? taskShortcut.current : drawer.trigger.current;
  const sidebarOpen = useRef(collaborationOpen); sidebarOpen.current = collaborationOpen;
  const [sidebarVisited, setSidebarVisited] = useState(collaborationOpen);
  useEffect(() => { if (collaborationOpen) setSidebarVisited(true); }, [collaborationOpen]);
  const tasks = useRef<HTMLDivElement>(null); const focusPending = useRef(false);
  const sidebarContent = useRef<HTMLDivElement>(null);
  const scrollPositions = useRef<Record<string, number>>({});
  const restoredView = useRef<string | null>(null);
  const pinned = useRef<HTMLDivElement>(null); const focusReading = useRef(false);
  const inspecting = !!inspectorKey && !!inspector;
  const reading = !inspecting && !!material && sideView === 'material';
  const frame = useRef<HTMLElement>(null); const [frameWidth, setFrameWidth] = useState(0);
  const [readerWidth, setReaderWidth] = useState(() => {
    try {
      const value = Number(window.localStorage.getItem(PANEL_WIDTH));
      return value >= MIN_PANE_WIDTH && value <= MAX_PANE_WIDTH ? value : DEFAULT_DOCK_WIDTH;
    } catch {
      return DEFAULT_DOCK_WIDTH;
    }
  });
  const [paneResized, setPaneResized] = useState(() => {
    try {
      return window.localStorage.getItem(PANEL_RESIZED) === 'true';
    } catch {
      return false;
    }
  });
  const dragging = useRef(false);
  const dragOrigin = useRef<{ clientX: number; startWidth: number } | null>(null);
  const [paneMode, setPaneMode] = useState<PaneMode>(readPaneMode);
  const lastSplitMode = useRef<Exclude<PaneMode, 'full'>>(paneMode === 'full' ? 'dock' : paneMode);
  if (paneMode !== 'full') lastSplitMode.current = paneMode;
  const manualModeByView = useRef<Partial<Record<WorkspaceView | 'reading', PaneMode>>>({});
  const expandButton = useRef<HTMLButtonElement>(null);
  const [savedLayout, setSavedLayout] = useState(readWorkspaceLayout);
  const [layoutNotice, setLayoutNotice] = useState('');

  const hasExtraViews = !!team || !!materials || !!files || !!diagrams || !!browser || !!gitView;
  const activeWorkspaceView: WorkspaceView =
    workspaceView === 'files' && files ? 'files'
    : workspaceView === 'diagrams' && diagrams ? 'diagrams'
    : workspaceView === 'browser' && browser ? 'browser'
    : workspaceView === 'materials' && materials ? 'materials'
    : workspaceView === 'team' && team ? 'team'
    : workspaceView === 'git' && gitView ? 'git'
    : 'tasks';
  const showTasks = !inspecting && !reading && (!hasExtraViews || activeWorkspaceView === 'tasks');
  const hasWorkspaceViews = !!onWorkspaceView && hasExtraViews;
  const modeScope: WorkspaceView | 'reading' = reading ? 'reading' : activeWorkspaceView;

  const compactReading = reading && (drawer.narrow || (frameWidth > 0 && frameWidth < 880));
  const effectivePaneMode: PaneMode = !collaborationOpen
    ? paneMode
    : compactReading
      ? 'full'
      : drawer.narrow
        ? (paneMode === 'full' ? 'full' : 'dock')
        : paneMode === 'studio' && frameWidth > 0 && frameWidth < 840
          ? (frameWidth >= 740 ? 'split' : 'dock')
          : paneMode === 'split' && frameWidth > 0 && frameWidth < 740
            ? 'dock'
            : paneMode;
  const paneOnly = collaborationOpen && (effectivePaneMode === 'full' || compactReading);
  const readerOnly = paneOnly && reading;
  const materialExpanded = reading && effectivePaneMode === 'full' && !compactReading;

  const maximumReaderWidth = Math.max(MIN_PANE_WIDTH, Math.min(MAX_PANE_WIDTH, frameWidth ? frameWidth - MIN_CHAT_WIDTH : MAX_PANE_WIDTH));
  const allowedSteps = allowedPaneSteps(maximumReaderWidth);
  const paneStep = snapPaneStep(readerWidth, maximumReaderWidth);
  const showResizeHandle = collaborationOpen && !paneOnly && !drawer.narrow;
  const showContextRail = !!contextRail && !collaborationOpen && !drawer.narrow && contextRailOpen && (frameWidth === 0 || frameWidth >= 980);

  useEffect(() => { try { window.localStorage.setItem(PANEL_WIDTH, String(paneStep.width)); } catch { /* This window still retains its chosen width. */ } }, [paneStep.width]);
  useEffect(() => {
    try {
      if (paneResized) window.localStorage.setItem(PANEL_RESIZED, 'true');
      else window.localStorage.removeItem(PANEL_RESIZED);
    } catch { /* This window still retains its custom resize state. */ }
  }, [paneResized]);
  useEffect(() => { savePaneMode(paneMode); }, [paneMode]);

  function selectPaneMode(next: PaneMode, scope: WorkspaceView | 'reading' = modeScope) {
    if (navigationLocked) return;
    manualModeByView.current[scope] = next;
    if (next !== 'full') lastSplitMode.current = next;
    setPaneResized(false);
    setPaneMode(next);
  }

  // Gently upgrade narrow dock to spacious studio/split when entering Draw.io or Built-in Browser on desktop.
  useEffect(() => {
    if (!collaborationOpen || inspecting || reading) return;
    if (activeWorkspaceView !== 'diagrams' && activeWorkspaceView !== 'browser') return;
    if (manualModeByView.current[activeWorkspaceView]) return;
    if (paneResized || paneMode !== 'dock' || paneStep.width > DEFAULT_DOCK_WIDTH) return;
    if (drawer.narrow || window.innerWidth < 1040) return;
    const nextMode: PaneMode = frameWidth > 0 && frameWidth < 840 ? 'split' : 'studio';
    lastSplitMode.current = nextMode;
    setPaneMode(nextMode);
  }, [collaborationOpen, inspecting, reading, activeWorkspaceView, drawer.narrow, paneResized, paneMode, paneStep.width, frameWidth]);

  const previousDraftFocus = useRef(draftFocusRequest);
  useLayoutEffect(() => {
    if (previousDraftFocus.current === draftFocusRequest) return;
    previousDraftFocus.current = draftFocusRequest;
    setPaneMode(current => current === 'full' ? lastSplitMode.current : current);
    if (collaborationOpen && (drawer.narrow || compactReading)) onToggleCollaboration();
  }, [draftFocusRequest, collaborationOpen, drawer.narrow, compactReading, onToggleCollaboration]);
  useLayoutEffect(() => {
    const element = frame.current; if (!element) return;
    const measure = () => { const width = element.getBoundingClientRect().width; if (width > 0) setFrameWidth(width); };
    measure(); const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(measure);
    observer?.observe(element); window.addEventListener('resize', measure);
    return () => { observer?.disconnect(); window.removeEventListener('resize', measure); };
  }, []);
  function setResizing(active: boolean) {
    dragging.current = active;
    if (active) document.body.dataset.resizing = 'true';
    else {
      dragOrigin.current = null;
      delete document.body.dataset.resizing;
    }
  }
  useEffect(() => {
    if (!showResizeHandle) { dragging.current = false; dragOrigin.current = null; delete document.body.dataset.resizing; }
  }, [showResizeHandle]);
  useEffect(() => () => { delete document.body.dataset.resizing; }, []);
  useLayoutEffect(() => {
    if (!paneOnly || !visible || hasBlockingOverlay()) return;
    if (reading) {
      pinned.current?.querySelector<HTMLElement>('.material-dock-reading')?.focus({ preventScroll: true });
    } else {
      const active = document.activeElement;
      if (!active || !drawer.panel.current?.contains(active)) {
        (drawer.panel.current?.querySelector<HTMLElement>('.pane-back-to-chat')
          ?? drawer.panel.current?.querySelector<HTMLElement>('[data-context-heading]'))?.focus({ preventScroll: true });
      }
    }
  }, [paneOnly, reading, visible, drawer.panel]);
  function returnToChat() {
    if (navigationLocked) return;
    const fallback = lastSplitMode.current;
    if (paneMode === 'full') {
      manualModeByView.current[modeScope] = fallback;
      setPaneMode(fallback);
    }
    if (compactReading) closeSidebar();
    else window.requestAnimationFrame(() => expandButton.current?.focus({ preventScroll: true }));
  }
  function closeSidebar() {
    if (navigationLocked) return;
    rememberPosition();
    if (paneMode === 'full') setPaneMode(lastSplitMode.current);
    onToggleCollaboration();
    window.requestAnimationFrame(() => {
      const trigger = sidebarTrigger();
      if (!sidebarOpen.current && !document.querySelector('[role="dialog"][aria-modal="true"]') && !trigger?.closest('[hidden], [inert]')) trigger?.focus({ preventScroll: true });
    });
  }
  const contextView = inspecting ? `inspector:${inspectorKey}` : reading ? 'reading' : showTasks ? 'tasks' : activeWorkspaceView;
  const contextLabel = inspecting
    ? (inspectorTitle ?? '详情')
    : reading
      ? (readingTitle ?? '资料阅读')
      : activeWorkspaceView === 'files'
        ? '工作区文件'
        : activeWorkspaceView === 'diagrams'
          ? '画板'
          : activeWorkspaceView === 'browser'
            ? '浏览器'
            : activeWorkspaceView === 'team'
              ? '团队与模式'
              : activeWorkspaceView === 'git'
                ? '变更与快照'
                : activeWorkspaceView === 'materials'
                  ? '本对话资料'
                  : '任务';
  const controlsInSidebar = collaborationOpen && (drawer.narrow || paneOnly);
  function rememberPosition() {
    if (visible && collaborationOpen && sidebarContent.current && restoredView.current === contextView) scrollPositions.current[contextView] = sidebarContent.current.scrollTop;
  }
  useLayoutEffect(() => {
    const element = sidebarContent.current;
    if (!visible || !collaborationOpen || !element) { restoredView.current = null; return; }
    element.scrollTop = scrollPositions.current[contextView] ?? 0;
    restoredView.current = contextView;
  }, [contextView, collaborationOpen, visible]);
  function focusAttention() {
    const heading = tasks.current?.querySelector<HTMLElement>('[data-attention-heading]');
    const content = sidebarContent.current;
    if (content && heading) content.scrollTop = Math.max(0, content.scrollTop + heading.getBoundingClientRect().top - content.getBoundingClientRect().top - 8);
    heading?.focus({ preventScroll: true });
  }
  function showPending() {
    rememberPosition();
    if (showTasks && collaborationOpen) focusAttention();
    else focusPending.current = true;
    onShowPending?.();
  }
  const pendingAction = pendingLabel && onShowPending && <button type="button" className="context-pending" onClick={showPending} disabled={navigationLocked} aria-label="查看待处理事项">{pendingLabel}</button>;
  useLayoutEffect(() => {
    if (!focusPending.current || !showTasks || !collaborationOpen) return;
    focusPending.current = false;
    focusAttention();
  }, [showTasks, collaborationOpen, drawer.panel]);
  useLayoutEffect(() => {
    if (!focusReading.current || !reading || !collaborationOpen) return;
    focusReading.current = false;
    pinned.current?.querySelector<HTMLElement>('.material-dock-reading')?.focus({ preventScroll: true });
  }, [reading, collaborationOpen]);
  const previousMaterialFocus = useRef(materialFocusRequest);
  useEffect(() => {
    if (previousMaterialFocus.current === materialFocusRequest) return;
    previousMaterialFocus.current = materialFocusRequest;
    if (!visible || !collaborationOpen || document.querySelector('[role="dialog"][aria-modal="true"]')) return;
    // Explicit pin/unpin intent runs after the library restores its opener; background reads do not move focus.
    const findTarget = () =>
      reading
        ? pinned.current?.querySelector<HTMLElement>('.material-dock-reading')
        : drawer.panel.current?.querySelector<HTMLElement>('[data-context-heading]');
    const target = findTarget();
    if (target) {
      target.focus({ preventScroll: true });
      return;
    }
    // MaterialDock is lazy-loaded inside Suspense; focus once it resolves and mounts.
    const host = reading ? pinned.current : drawer.panel.current;
    if (!host || typeof MutationObserver === 'undefined') return;
    const observer = new MutationObserver(() => {
      if (document.querySelector('[role="dialog"][aria-modal="true"]')) return;
      const mounted = findTarget();
      if (mounted) {
        observer.disconnect();
        mounted.focus({ preventScroll: true });
      }
    });
    observer.observe(host, { childList: true, subtree: true });
    return () => observer.disconnect();
  }, [materialFocusRequest, visible, collaborationOpen, reading, drawer.panel]);
  function choose(view: WorkspaceView, fromShortcut = false) {
    if (navigationLocked) return;
    rememberPosition();
    returnToTask.current = fromShortcut;
    onSideView?.('collaboration'); onWorkspaceView?.(view);
    if (!collaborationOpen) onToggleCollaboration();
    window.requestAnimationFrame(() => {
      const panel = drawer.panel.current;
      if (!sidebarOpen.current || panel?.closest('[hidden], [inert]') || document.querySelector('[role="dialog"][aria-modal="true"]')) return;
      (panel?.querySelector<HTMLElement>(`[data-context-view="${view}"]`) ?? panel?.querySelector<HTMLElement>('[data-context-heading]'))?.focus({ preventScroll: true });
    });
  }
  function continueReading(fromMenu = false) {
    if (navigationLocked || !onSideView) return;
    rememberPosition();
    if (fromMenu) returnToTask.current = false;
    focusReading.current = true; onSideView('material');
    if (!collaborationOpen) onToggleCollaboration();
  }
  function resolveAvailableView(view: WorkspaceLayout['view']): WorkspaceView {
    if (view === 'files' && files) return 'files';
    if (view === 'diagrams' && diagrams) return 'diagrams';
    if (view === 'browser' && browser) return 'browser';
    if (view === 'team' && team) return 'team';
    if (view === 'git' && gitView) return 'git';
    if ((view === 'materials' || view === 'reading') && materials) return 'materials';
    return 'tasks';
  }
  function applyLayout(action: WorkspaceLayoutAction): boolean {
    if (!visible || navigationLocked) return false;
    setLayoutNotice('');
    if (action === 'save') {
      const layoutView: WorkspaceLayout['view'] = reading ? 'reading' : activeWorkspaceView;
      const value: WorkspaceLayout = { open: collaborationOpen, view: layoutView, width: paneStep.width, paneMode };
      const stored = saveWorkspaceLayout(value); setSavedLayout(value);
      setLayoutNotice(stored ? '当前布局已保存' : '浏览器未允许保存；当前窗口仍可恢复');
      return true;
    }
    if (action === 'dock' || action === 'split' || action === 'studio' || action === 'full') {
      if (action === 'dock') setReaderWidth(DEFAULT_DOCK_WIDTH);
      selectPaneMode(action);
      if (!collaborationOpen) onToggleCollaboration();
      return true;
    }
    const saved = action === 'restore' ? readWorkspaceLayout() ?? savedLayout : null;
    if (action === 'restore' && !saved) return false;
    if (saved) {
      setReaderWidth(saved.width);
      const restoredMode: PaneMode = saved.paneMode ?? 'dock';
      setPaneResized(false);
      const targetScope: WorkspaceView | 'reading' = saved.view === 'reading' && material && onSideView ? 'reading' : resolveAvailableView(saved.view);
      manualModeByView.current[targetScope] = restoredMode;
      if (restoredMode !== 'full') lastSplitMode.current = restoredMode;
      setPaneMode(restoredMode);
    }
    if (action === 'focus' || (saved && !saved.open)) {
      if (paneMode === 'full' && !saved) setPaneMode(lastSplitMode.current);
      if (collaborationOpen) closeSidebar();
      return true;
    }
    if (!saved && paneMode === 'full') setPaneMode(lastSplitMode.current);
    const targetView = saved?.view ?? action;
    if (targetView === 'reading' && material && onSideView) continueReading(true);
    else choose(resolveAvailableView(targetView as WorkspaceLayout['view']));
    return true;
  }
  const layoutHandler = useRef(applyLayout); layoutHandler.current = applyLayout;
  useEffect(() => {
    const listener = (event: Event) => {
      const action: unknown = (event as CustomEvent).detail;
      if (isWorkspaceLayoutAction(action) && layoutHandler.current(action)) event.preventDefault();
    };
    window.addEventListener(WORKSPACE_LAYOUT_REQUEST, listener);
    return () => window.removeEventListener(WORKSPACE_LAYOUT_REQUEST, listener);
  }, []);

  const studioToggleHandler = useRef<() => void>(() => {});
  studioToggleHandler.current = () => {
    if (!visible || navigationLocked) return;
    if (!collaborationOpen) {
      const nextMode: PaneMode = drawer.narrow ? 'dock' : (frameWidth > 0 && frameWidth < 840 ? 'split' : 'studio');
      if (nextMode !== 'dock') {
        lastSplitMode.current = nextMode;
        manualModeByView.current[modeScope] = nextMode;
        setPaneMode(nextMode);
      }
      onToggleCollaboration();
      return;
    }
    if (drawer.narrow) return;
    if (effectivePaneMode === 'dock') {
      const nextMode: PaneMode = frameWidth > 0 && frameWidth < 840 ? 'split' : 'studio';
      selectPaneMode(nextMode);
    } else {
      selectPaneMode('dock');
    }
  };
  useEffect(() => {
    if (!visible) return;
    let composing = false;
    const start = () => { composing = true; };
    const end = () => { composing = false; };
    const onKeyDown = (event: KeyboardEvent) => {
      if (composing || document.visibilityState === 'hidden') return;
      if (!isStudioToggleShortcut(event)) return;
      if (hasBlockingOverlay()) return;
      event.preventDefault();
      studioToggleHandler.current();
    };
    document.addEventListener('keydown', onKeyDown);
    document.addEventListener('compositionstart', start, true);
    document.addEventListener('compositionend', end, true);
    return () => {
      document.removeEventListener('keydown', onKeyDown);
      document.removeEventListener('compositionstart', start, true);
      document.removeEventListener('compositionend', end, true);
    };
  }, [visible]);

  const returnToChatRef = useRef(returnToChat);
  returnToChatRef.current = returnToChat;
  useEffect(() => {
    if (!paneOnly || !visible) return;
    let composing = false;
    const start = () => { composing = true; };
    const end = () => { composing = false; };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || composing || event.isComposing || event.keyCode === 229) return;
      if (navigationLocked || hasBlockingOverlay()) return;
      const target = event.target instanceof HTMLElement ? event.target : null;
      if (target && (target.matches('input, textarea, select') || target.isContentEditable)) return;
      event.preventDefault();
      returnToChatRef.current();
    };
    document.addEventListener('keydown', onKeyDown);
    document.addEventListener('compositionstart', start, true);
    document.addEventListener('compositionend', end, true);
    return () => {
      document.removeEventListener('keydown', onKeyDown);
      document.removeEventListener('compositionstart', start, true);
      document.removeEventListener('compositionend', end, true);
    };
  }, [paneOnly, visible, navigationLocked]);

  const showUnifiedOverflow = !!menuItems || !controls;
  const readingBackTarget: WorkspaceView | null = readingReturnView ?? (materials ? 'materials' : files ? 'files' : null);
  const fullHeightSurface = inspecting || (!reading && (activeWorkspaceView === 'team' || activeWorkspaceView === 'files' || activeWorkspaceView === 'diagrams' || activeWorkspaceView === 'browser' || activeWorkspaceView === 'git'));

  const studioShortcut = isMac() ? '⇧⌘\\' : 'Ctrl+Shift+\\';
  const isPaneExpanded = effectivePaneMode !== 'dock';
  const expandLabel = isPaneExpanded
    ? (effectivePaneMode === 'full'
      ? (reading ? '恢复并排阅读' : '退出全宽专注')
      : '恢复标准侧栏')
    : (reading ? '放大阅读' : drawer.narrow ? '全宽专注' : '展开宽屏面板');
  const expandHint = isPaneExpanded
    ? (effectivePaneMode === 'full' ? `${expandLabel}（Esc）` : `${expandLabel}（${studioShortcut}）`)
    : (reading || drawer.narrow ? expandLabel : `${expandLabel}（${studioShortcut}）`);
  const paneExpandToggle = !compactReading && <Hint label={expandHint}>
    <button
      ref={expandButton}
      type="button"
      className="icon-button pane-expand-toggle"
      data-pane-mode-option={isPaneExpanded ? 'restore' : (reading || drawer.narrow ? 'full' : 'studio')}
      aria-label={expandLabel}
      aria-pressed={isPaneExpanded}
      disabled={navigationLocked}
      onClick={() => {
        if (effectivePaneMode === 'full') returnToChat();
        else if (isPaneExpanded) selectPaneMode('dock');
        else if (reading || drawer.narrow) selectPaneMode('full');
        else selectPaneMode(frameWidth > 0 && frameWidth < 840 ? 'split' : 'studio');
      }}
    >{isPaneExpanded ? <Minimize2 size={16} strokeWidth={1.75}/> : <Maximize2 size={16} strokeWidth={1.75}/>}</button>
  </Hint>;

  const backToChatPill = paneOnly && <button type="button" className="pane-back-to-chat" disabled={navigationLocked} onClick={returnToChat}><ArrowLeft size={14} strokeWidth={1.75}/><span>返回对话</span></button>;

  return <section
    ref={frame}
    data-pane-size={paneStep.size}
    data-collab-size={paneStep.size}
    data-pane-mode={effectivePaneMode}
    data-pane-resized={paneResized ? 'true' : undefined}
    className={`chat-workspace ${collaborationOpen ? 'collaboration-visible' : ''} ${reading ? 'material-visible' : ''}${readerOnly ? ' material-single' : ''}${materialExpanded ? ' material-expanded' : ''}${paneOnly ? ' pane-full' : ''}${fullHeightSurface ? ' context-detail-visible' : ''}`}
    aria-label="对话工作台"
  >
    <div className="chat-main" hidden={paneOnly} inert={paneOnly}>
      <header className="chat-header">
        {navigationControl}
        <div className="chat-header-identity">
          {identity}
          <div className="chat-heading">
            <div className="chat-title-row"><h1 title={title} tabIndex={-1} data-chat-heading>{title}</h1></div>
            <div className="chat-context-line">{subtitle && <p className="chat-subtitle">{subtitle}</p>}{status}{summary}</div>
          </div>
        </div>
        <div className="chat-header-controls">
          {!controlsInSidebar && pendingAction}
          <span className="chat-transcript-tools" data-conversation-tools/>
          <Hint label={collaborationOpen ? '收起右栏' : '打开右栏'}><button
            ref={setPanelToggleRef}
            type="button"
            className="button quiet small chat-task-shortcut"
            aria-label={collaborationOpen ? '收起右栏' : '打开右栏'}
            aria-expanded={collaborationOpen}
            aria-controls={collaborationOpen ? 'collaboration-sidebar' : undefined}
            disabled={navigationLocked}
            onClick={() => {
              returnToTask.current = true;
              if (collaborationOpen) closeSidebar();
              else onToggleCollaboration();
            }}
          >
            <PanelRight size={16} strokeWidth={1.75}/>
            {taskCount > 0 && <span className="chat-task-count tabular-nums">{taskCount}</span>}
          </button></Hint>
          {showUnifiedOverflow && <div className="chat-context-actions" role="group" aria-label="对话工具">
            <NavigationMenu label="对话工具" icon={<MoreHorizontal size={16} strokeWidth={1.75}/>} chatFocus disabled={navigationLocked || menuDisabled}>
              {menuItems}
              {contextRail && onToggleContextRail && (
                <button type="button" aria-pressed={contextRailOpen} onClick={onToggleContextRail}>
                  <PanelRightDashed size={14} strokeWidth={1.75}/>{contextRailOpen ? '隐藏卡片' : '显示卡片'}
                </button>
              )}
              <h3>工作台布局</h3>
              <button type="button" onClick={() => applyLayout('focus')}><MessageSquare size={14} strokeWidth={1.75}/>专注聊天</button>
              <button type="button" aria-pressed={collaborationOpen && effectivePaneMode === 'dock'} onClick={() => applyLayout('dock')}><PanelRight size={14} strokeWidth={1.75}/>标准侧栏</button>
              <button type="button" aria-pressed={collaborationOpen && effectivePaneMode === 'split'} onClick={() => applyLayout('split')}><Columns2 size={14} strokeWidth={1.75}/>50/50 分屏</button>
              <button type="button" aria-pressed={collaborationOpen && effectivePaneMode === 'studio'} onClick={() => applyLayout('studio')}><Columns3 size={14} strokeWidth={1.75}/>宽屏工作室</button>
              <button type="button" aria-pressed={collaborationOpen && effectivePaneMode === 'full'} onClick={() => applyLayout('full')}><Maximize2 size={14} strokeWidth={1.75}/>全宽专注</button>
              <button type="button" onClick={() => applyLayout('save')}><BookmarkCheck size={14} strokeWidth={1.75}/>{layoutNotice === '当前布局已保存' ? '已保存当前布局' : '保存当前布局'}</button>
              <button type="button" disabled={!savedLayout} onClick={() => applyLayout('restore')}><RotateCcw size={14} strokeWidth={1.75}/>恢复已保存布局</button>
            </NavigationMenu>
          </div>}
          {!menuItems && controls}
        </div>
      </header>
      {layoutNotice && <p className="sr-only" role="status">{layoutNotice}</p>}
      <div className="chat-main-body">
        <div className="chat-main-stage">
          {conversation}
          <div className="chat-composer-region">{!controlsInSidebar && executionControls}<div className="chat-dock">{composer}</div></div>
        </div>
        {showContextRail && contextRail}
      </div>
    </div>
    {showResizeHandle && <div
      className="material-resize-handle context-resize-handle"
      role="separator"
      aria-label="调整右栏宽度"
      aria-orientation="vertical"
      aria-valuemin={PANE_STEPS[0].width}
      aria-valuemax={allowedSteps[allowedSteps.length - 1].width}
      aria-valuenow={paneStep.width}
      aria-valuetext={`右栏宽度 ${paneStep.width} 像素`}
      tabIndex={0}
      title="调整右栏宽度"
      onDoubleClick={() => {
        setPaneResized(false);
        if (effectivePaneMode === 'dock') setReaderWidth(DEFAULT_DOCK_WIDTH);
      }}
      onPointerDown={event => {
        if (event.button !== 0) return;
        const measured = drawer.panel.current?.getBoundingClientRect().width ?? 0;
        const startWidth = measured > 0 ? measured : paneStep.width;
        dragOrigin.current = { clientX: event.clientX, startWidth };
        setResizing(true);
        event.currentTarget.setPointerCapture(event.pointerId);
        event.preventDefault();
      }}
      onPointerMove={event => {
        if (!dragging.current || !frame.current) return;
        const origin = dragOrigin.current;
        const targetWidth = origin
          ? origin.startWidth + (origin.clientX - event.clientX)
          : frame.current.getBoundingClientRect().right - event.clientX;
        const snapped = snapPaneStep(targetWidth, maximumReaderWidth);
        setPaneResized(true);
        setReaderWidth(snapped.width);
      }}
      onPointerUp={event => { setResizing(false); if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId); }}
      onPointerCancel={() => { setResizing(false); }}
      onLostPointerCapture={() => { setResizing(false); }}
      onKeyDown={event => {
        if (event.nativeEvent.isComposing) return;
        const measured = !paneResized && effectivePaneMode !== 'dock'
          ? (drawer.panel.current?.getBoundingClientRect().width ?? 0)
          : 0;
        const baseStep = measured > 0 ? snapPaneStep(measured, maximumReaderWidth) : paneStep;
        const currentIndex = Math.max(0, allowedSteps.findIndex(step => step.size === baseStep.size));
        if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
          event.preventDefault();
          const nextIndex = Math.max(0, Math.min(allowedSteps.length - 1, currentIndex + (event.key === 'ArrowLeft' ? 1 : -1)));
          setPaneResized(true);
          setReaderWidth(allowedSteps[nextIndex].width);
        } else if (event.key === 'Home' || event.key === 'End') {
          event.preventDefault();
          setPaneResized(true);
          setReaderWidth(event.key === 'Home' ? allowedSteps[0].width : allowedSteps[allowedSteps.length - 1].width);
        }
      }}
    />}
    {collaborationOpen && drawer.narrow && !paneOnly && (
      <div
        className="collaboration-drawer-scrim"
        aria-hidden="true"
        onClick={() => { if (!navigationLocked) closeSidebar(); }}
      />
    )}
    {(collaborationOpen || sidebarVisited) && <aside
      ref={drawer.panel}
      hidden={!collaborationOpen}
      inert={!collaborationOpen || !visible}
      data-active-view={workspaceView}
      className={`collaboration-sidebar ${reading ? 'reading-material' : ''}${fullHeightSurface ? ' has-context-surface' : ''}${inspecting ? ' is-inspecting' : ''}`}
      id="collaboration-sidebar"
      aria-label={material ? '协作与固定资料' : '任务与执行者'}
      onKeyDown={event => {
        if (event.key === 'Escape' && !event.defaultPrevented && !event.nativeEvent.defaultPrevented && !event.nativeEvent.isComposing && event.keyCode !== 229 && !hasBlockingOverlay()) {
          if (isEditableTarget(event.target)) {
            event.stopPropagation();
            if (event.target instanceof HTMLElement) event.target.blur();
            return;
          }
          event.preventDefault();
          event.stopPropagation();
          if (paneOnly) returnToChat();
          else if (inspecting && onInspectorBack) {
            if (!navigationLocked) onInspectorBack();
          } else if (!reading && (activeWorkspaceView === 'team' || activeWorkspaceView === 'git') && onWorkspaceView) {
            if (!navigationLocked) choose('tasks', returnToTask.current);
          } else closeSidebar();
        }
      }}
    >
      <header className="context-header">
        <div className="context-header-main">
          {inspecting ? <div className="context-heading-bar">
            {backToChatPill}
            {onInspectorBack && <IconButton size="xs" label={inspectorBackLabel ?? '返回'} icon={<ArrowLeft size={14} strokeWidth={1.75}/>} disabled={navigationLocked} onClick={onInspectorBack}/>}
            <h2 className="context-inspector-title" data-context-heading tabIndex={-1} title={inspectorTitle ?? contextLabel}>{inspectorTitle ?? contextLabel}</h2>
          </div> : reading ? <div className="context-heading-bar">
            {paneOnly ? backToChatPill
              : readingBackTarget && onWorkspaceView ? <IconButton size="xs" label={readingBackTarget === 'files' ? '返回文件列表' : '返回资料列表'} icon={<ArrowLeft size={14} strokeWidth={1.75}/>} disabled={navigationLocked} onClick={() => choose(readingBackTarget, returnToTask.current)}/> : null}
            <h2 className="context-inspector-title" data-context-heading tabIndex={-1} title={readingTitle ?? '资料阅读'}>{readingTitle ?? '资料阅读'}</h2>
          </div> : activeWorkspaceView === 'team' || activeWorkspaceView === 'git' ? <div className="context-heading-bar">
            {backToChatPill}
            <IconButton
              size="xs"
              label="返回"
              icon={<ArrowLeft size={14} strokeWidth={1.75}/>}
              disabled={navigationLocked}
              onClick={() => onWorkspaceView ? choose('tasks', returnToTask.current) : closeSidebar()}
            />
            <h2 className="context-inspector-title" data-context-heading tabIndex={-1} title={activeWorkspaceView === 'team' ? '团队与模式' : '变更与快照'}>
              {activeWorkspaceView === 'team' ? '团队与模式' : '变更与快照'}
            </h2>
          </div> : <>
            {backToChatPill}
            {hasWorkspaceViews && !paneOnly && <span className="context-drawer-title" aria-hidden="true">工作区</span>}
            <h2 className={hasWorkspaceViews ? 'sr-only' : undefined} data-context-heading tabIndex={-1}>{contextLabel}</h2>
            {hasWorkspaceViews && <div className="context-view-buttons" role="group" aria-label="协作内容">
              <button type="button" data-context-view="tasks" aria-pressed={showTasks} disabled={navigationLocked} onClick={() => choose('tasks', returnToTask.current)}><ListChecks size={14} strokeWidth={1.75}/>任务</button>
              {files && <button type="button" data-context-view="files" aria-pressed={activeWorkspaceView === 'files'} disabled={navigationLocked} onClick={() => choose('files', returnToTask.current)}><Files size={14} strokeWidth={1.75}/>文件</button>}
              {diagrams && <button type="button" data-context-view="diagrams" aria-pressed={activeWorkspaceView === 'diagrams'} disabled={navigationLocked} onClick={() => choose('diagrams', returnToTask.current)}><PenTool size={14} strokeWidth={1.75}/>画板{diagramBadge != null && diagramBadge > 0 && <span className="context-view-badge tabular-nums">{diagramBadge}</span>}</button>}
              {browser && <button type="button" data-context-view="browser" aria-pressed={activeWorkspaceView === 'browser'} disabled={navigationLocked} onClick={() => choose('browser', returnToTask.current)}><Globe size={14} strokeWidth={1.75}/>浏览器{browserActive && <i className="context-view-live-dot" aria-hidden="true"/>}</button>}
              {materials && <button type="button" data-context-view="materials" aria-pressed={activeWorkspaceView === 'materials'} disabled={navigationLocked} onClick={() => choose('materials', returnToTask.current)}><BookOpen size={14} strokeWidth={1.75}/>资料</button>}
            </div>}
          </>}
          <div className="context-layout-actions">
            {controlsInSidebar && pendingAction}
            <span className="context-task-tools" data-collaboration-tools hidden={!showTasks}/>
            {(gitView || onOpenGit) && !inspecting && !reading && activeWorkspaceView !== 'git' && <IconButton label="查看变更与快照" title="变更与快照" icon={<GitBranch size={16} strokeWidth={1.75}/>} disabled={navigationLocked} onClick={() => onOpenGit ? onOpenGit() : choose('git', returnToTask.current)}/>}
            {!inspecting && !reading && material && onSideView && <IconButton label="继续阅读" icon={<BookOpenText size={16} strokeWidth={1.75}/>} disabled={navigationLocked} onClick={() => continueReading()}/>}
            {paneExpandToggle}
            <IconButton label="关闭右栏" icon={<PanelRightClose size={16} strokeWidth={1.75}/>} disabled={navigationLocked} onClick={closeSidebar}/>
          </div>
        </div>
      </header>
      <div ref={sidebarContent} className="collaboration-content" onScroll={event => { if (event.target === event.currentTarget) rememberPosition(); }}>
        <div ref={tasks} className="collaboration-body" hidden={!showTasks}>{collaboration}</div>
        {files && <div className="collaboration-view-surface collaboration-files-surface" hidden={inspecting || reading || activeWorkspaceView !== 'files'}>{files}</div>}
        {diagrams && <div className="collaboration-view-surface collaboration-diagrams-surface" hidden={inspecting || reading || activeWorkspaceView !== 'diagrams'}>{diagrams}</div>}
        {browser && <div className="collaboration-view-surface collaboration-browser-surface" hidden={inspecting || reading || activeWorkspaceView !== 'browser'}>{browser}</div>}
        {gitView && <div className="collaboration-view-surface collaboration-git-surface" hidden={inspecting || reading || activeWorkspaceView !== 'git'}>{gitView}</div>}
        {team && <div className="collaboration-team-surface" hidden={inspecting || reading || activeWorkspaceView !== 'team'}>{team}</div>}
        {materials && <div className="collaboration-body" hidden={inspecting || reading || activeWorkspaceView !== 'materials'}>{materials}</div>}
        {material && <div ref={pinned} className="chat-pinned-material" hidden={!reading}>{material}</div>}
        {inspector && <div className="chat-context-inspector" hidden={!inspecting}>{inspector}</div>}
      </div>
      {controlsInSidebar && executionControls}
    </aside>}
  </section>;
}

export { ConversationWelcome, type ConversationWelcomeProps, type ReadyAgentChip, type WelcomeStarter } from './ConversationWelcome';

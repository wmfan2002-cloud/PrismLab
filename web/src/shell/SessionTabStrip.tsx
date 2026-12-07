import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
  type WheelEvent,
} from 'react';
import { createPortal } from 'react-dom';
import {
  ArrowRightToLine,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  CircleX,
  Copy,
  Download,
  GitFork,
  ListX,
  PencilLine,
  Pin,
  PinOff,
  Plus,
  Search,
  X,
} from 'lucide-react';
import AgentAvatar from '../chat/AgentAvatar';
import { useCloseFreeze } from './useCloseFreeze';

export type SessionTabStatus = 'working' | 'needs_you' | 'idle';

export type SessionTabItem = {
  id: string;
  conversationId?: string;
  title: string;
  projectName?: string | null;
  coordinatorRuntime?: string | null;
  coordinatorLabel?: string | null;
  pinned?: boolean;
  status?: SessionTabStatus;
  closable?: boolean;
};

export type SessionTabStripProps = {
  tabs: readonly SessionTabItem[];
  activeTabId: string | null;
  multiProject?: boolean;
  closeFreezeDelayMs?: number;
  newTabLabel?: string;
  onSelectTab: (tabId: string) => void;
  onCloseTab?: (tabId: string) => void;
  onNewTab?: () => void;
  onCloseOtherTabs?: (tabId: string) => void;
  onCloseTabsToRight?: (tabId: string) => void;
  onCloseIdleTabs?: () => void;
  onPinTab?: (tabId: string, pinned: boolean) => void;
  onRenameTab?: (tabId: string) => void;
  onCopyTabId?: (tabId: string) => void;
  onForkTab?: (tabId: string) => void;
  onExportTab?: (tabId: string) => void;
};

const STATUS_LABEL: Record<SessionTabStatus, string> = {
  working: '进行中',
  needs_you: '待处理',
  idle: '空闲',
};

type OverflowState = {
  hasOverflow: boolean;
  canScrollLeft: boolean;
  canScrollRight: boolean;
};

type TabManagerFilter = 'all' | 'working' | 'needs_you';

type ContextMenuState = {
  tabId: string;
  anchorCol: number;
};

const INITIAL_OVERFLOW: OverflowState = {
  hasOverflow: false,
  canScrollLeft: false,
  canScrollRight: false,
};

function snapAnchorColumn(clientX: number, fallbackLeft: number): number {
  const vw = typeof window !== 'undefined' && window.innerWidth > 0 ? window.innerWidth : 1280;
  const x = clientX > 0 ? clientX : fallbackLeft;
  const raw = Math.round((x / vw) * 25) * 4;
  return Math.max(0, Math.min(96, raw));
}

function renderTabLeading(tab: SessionTabItem, status: SessionTabStatus) {
  const runtime = tab.coordinatorRuntime?.trim();
  if (runtime) {
    return (
      <span className="session-tab-leading">
        <AgentAvatar runtime={runtime} className="session-tab-avatar" />
        {(status === 'working' || status === 'needs_you') && (
          <span className="session-tab-status-badge" data-status={status} aria-hidden="true" />
        )}
      </span>
    );
  }
  return <span className="session-tab-dot" data-status={status} aria-hidden="true" />;
}

/**
 * Browser-style horizontal session tab strip for the integrated titlebar.
 * Sizes 1–3 tabs cleanly at 220px, shrinks evenly toward 96px as more tabs open, then scrolls
 * with smooth chevron controls, shows each tab's coordinator avatar + live status badge,
 * offers a searchable Chrome-style Tab Manager popover with bulk hygiene actions,
 * supports right-click tab context menus, roving keyboard navigation, middle-click closing,
 * and strict-CSP `useCloseFreeze` width locking.
 */
export function SessionTabStrip({
  tabs,
  activeTabId,
  multiProject,
  closeFreezeDelayMs,
  newTabLabel = '新建对话',
  onSelectTab,
  onCloseTab,
  onNewTab,
  onCloseOtherTabs,
  onCloseTabsToRight,
  onCloseIdleTabs,
  onPinTab,
  onRenameTab,
  onCopyTabId,
  onForkTab,
  onExportTab,
}: SessionTabStripProps) {
  const idPrefix = useId();
  const overflowMenuId = `${idPrefix}-overflow-menu`;
  const shellRef = useRef<HTMLDivElement | null>(null);
  const stripRef = useRef<HTMLDivElement | null>(null);
  const overflowTriggerRef = useRef<HTMLButtonElement | null>(null);
  const overflowMenuRef = useRef<HTMLDivElement | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const contextMenuRef = useRef<HTMLDivElement | null>(null);
  const contextTriggerTabIdRef = useRef<string | null>(null);
  const tabWrapRefs = useRef<(HTMLDivElement | null)[]>([]);
  const tabButtonRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const middleClosedRef = useRef<string | null>(null);
  const { closeFrozen, frozenWidthStep, freeze, unfreezeNow } = useCloseFreeze(closeFreezeDelayMs);

  const [overflow, setOverflow] = useState<OverflowState>(INITIAL_OVERFLOW);
  const [overflowOpen, setOverflowOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  const [statusFilter, setStatusFilter] = useState<TabManagerFilter>('all');
  const [contextMenu, setContextMenu] = useState<ContextMenuState | null>(null);

  // Track which titles collide across distinct projects so redundant project suffixes are omitted.
  const collidingTitles = useMemo(() => {
    const projectsByTitle = new Map<string, Set<string>>();
    for (const tab of tabs) {
      const titleKey = tab.title.trim().toLocaleLowerCase();
      const projectKey = tab.projectName?.trim().toLocaleLowerCase();
      if (!titleKey || !projectKey) continue;
      const bucket = projectsByTitle.get(titleKey);
      if (bucket) bucket.add(projectKey);
      else projectsByTitle.set(titleKey, new Set([projectKey]));
    }
    const collisions = new Set<string>();
    for (const [titleKey, projects] of projectsByTitle) {
      if (projects.size > 1) collisions.add(titleKey);
    }
    return collisions;
  }, [tabs]);

  const shouldShowProjectTag = useCallback(
    (tab: SessionTabItem): boolean => {
      const project = tab.projectName?.trim();
      if (!project) return false;
      if (multiProject === false) return false;
      const normalizedTitle = tab.title.trim().toLocaleLowerCase();
      if (normalizedTitle === project.toLocaleLowerCase()) return false;
      if (multiProject === true) return true;
      return collidingTitles.has(normalizedTitle);
    },
    [collidingTitles, multiProject],
  );

  const activeIndex = tabs.findIndex(tab => tab.id === activeTabId);

  const workingCount = useMemo(
    () => tabs.filter(tab => (tab.status ?? 'idle') === 'working').length,
    [tabs],
  );
  const needsYouCount = useMemo(
    () => tabs.filter(tab => (tab.status ?? 'idle') === 'needs_you').length,
    [tabs],
  );
  const hasActiveOrAttentionTabs = workingCount > 0 || needsYouCount > 0;

  const hasClosableIdleTabs = useMemo(
    () =>
      tabs.some(
        tab =>
          tab.id !== activeTabId &&
          (tab.status ?? 'idle') === 'idle' &&
          tab.closable !== false &&
          !tab.pinned,
      ),
    [tabs, activeTabId],
  );

  const canCloseOtherForActive = useMemo(
    () =>
      Boolean(activeTabId) &&
      tabs.some(tab => tab.id !== activeTabId && tab.closable !== false && !tab.pinned),
    [tabs, activeTabId],
  );

  const effectiveStatusFilter: TabManagerFilter = hasActiveOrAttentionTabs ? statusFilter : 'all';

  const filteredTabs = useMemo(() => {
    const query = searchQuery.trim().toLocaleLowerCase();
    return tabs.filter(tab => {
      const status = tab.status ?? 'idle';
      if (effectiveStatusFilter === 'working' && status !== 'working') return false;
      if (effectiveStatusFilter === 'needs_you' && status !== 'needs_you') return false;
      if (!query) return true;
      const haystack = [
        tab.title,
        tab.projectName ?? '',
        tab.coordinatorLabel ?? '',
        tab.coordinatorRuntime ?? '',
        tab.conversationId ?? '',
        tab.id,
      ]
        .join('\n')
        .toLocaleLowerCase();
      return haystack.includes(query);
    });
  }, [tabs, searchQuery, effectiveStatusFilter]);

  const showOverflowTrigger = tabs.length >= 2 || overflow.hasOverflow;

  const hasContextMenuActions = Boolean(
    onPinTab ||
      onRenameTab ||
      onCopyTabId ||
      onForkTab ||
      onExportTab ||
      onCloseTab ||
      onCloseOtherTabs ||
      onCloseTabsToRight ||
      onCloseIdleTabs,
  );

  const contextTabIndex = contextMenu ? tabs.findIndex(tab => tab.id === contextMenu.tabId) : -1;
  const contextTab = contextTabIndex >= 0 ? tabs[contextTabIndex] : null;

  const measureOverflow = useCallback(() => {
    const el = stripRef.current;
    if (!el) {
      setOverflow(prev => (prev.hasOverflow || prev.canScrollLeft || prev.canScrollRight ? INITIAL_OVERFLOW : prev));
      return;
    }
    const hasOverflow = el.scrollWidth - el.clientWidth > 2;
    const canScrollLeft = hasOverflow && el.scrollLeft > 2;
    const canScrollRight = hasOverflow && el.scrollLeft + el.clientWidth < el.scrollWidth - 2;
    setOverflow(prev =>
      prev.hasOverflow === hasOverflow &&
      prev.canScrollLeft === canScrollLeft &&
      prev.canScrollRight === canScrollRight
        ? prev
        : { hasOverflow, canScrollLeft, canScrollRight },
    );
  }, []);

  useEffect(() => {
    measureOverflow();
    if (typeof window === 'undefined') return;
    const handleResize = () => measureOverflow();
    window.addEventListener('resize', handleResize);

    let observer: ResizeObserver | null = null;
    if (typeof ResizeObserver !== 'undefined') {
      observer = new ResizeObserver(() => measureOverflow());
      if (shellRef.current) observer.observe(shellRef.current);
      if (stripRef.current) observer.observe(stripRef.current);
    }
    return () => {
      window.removeEventListener('resize', handleResize);
      observer?.disconnect();
    };
  }, [measureOverflow, tabs, closeFrozen]);

  // Keep the active session tab scrolled into view when switching tabs on narrow viewports.
  useEffect(() => {
    if (activeIndex < 0) return;
    const wrap = tabWrapRefs.current[activeIndex];
    if (wrap && typeof wrap.scrollIntoView === 'function') {
      wrap.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    }
    measureOverflow();
  }, [activeIndex, activeTabId, measureOverflow]);

  // Close tab manager popover when trigger hides; clear stale search/filter on close and auto-focus search on open.
  useEffect(() => {
    if (overflowOpen && !showOverflowTrigger) {
      setOverflowOpen(false);
    }
  }, [overflowOpen, showOverflowTrigger]);

  useEffect(() => {
    if (!overflowOpen) {
      setSearchQuery('');
      setStatusFilter('all');
      return;
    }
    searchInputRef.current?.focus();
  }, [overflowOpen]);

  // Close tab manager popover on outside mousedown or Escape.
  useEffect(() => {
    if (!overflowOpen || typeof document === 'undefined') return;
    const handlePointerDown = (event: globalThis.MouseEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (overflowMenuRef.current?.contains(target) || overflowTriggerRef.current?.contains(target)) {
        return;
      }
      setOverflowOpen(false);
    };
    const handleKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        setOverflowOpen(false);
        overflowTriggerRef.current?.focus();
      }
    };
    document.addEventListener('mousedown', handlePointerDown);
    document.addEventListener('keydown', handleKeyDown);
    return () => {
      document.removeEventListener('mousedown', handlePointerDown);
      document.removeEventListener('keydown', handleKeyDown);
    };
  }, [overflowOpen]);

  // Close context menu if its target tab was removed.
  useEffect(() => {
    if (contextMenu && !contextTab) {
      setContextMenu(null);
    }
  }, [contextMenu, contextTab]);

  // Close right-click context menu on outside click, Escape, blur, or keyboard navigation.
  useEffect(() => {
    if (!contextMenu || typeof document === 'undefined') return;
    const restoreTabFocus = () => {
      const targetId = contextTriggerTabIdRef.current;
      if (!targetId) return;
      const idx = tabs.findIndex(tab => tab.id === targetId);
      if (idx >= 0) tabButtonRefs.current[idx]?.focus();
    };
    const handleMouseDown = (event: globalThis.MouseEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (contextMenuRef.current?.contains(target)) return;
      setContextMenu(null);
    };
    const handleKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        setContextMenu(null);
        restoreTabFocus();
        return;
      }
      if (
        event.key === 'ArrowDown' ||
        event.key === 'ArrowUp' ||
        event.key === 'Home' ||
        event.key === 'End'
      ) {
        const menuEl = contextMenuRef.current;
        if (!menuEl) return;
        const items = [...menuEl.querySelectorAll<HTMLButtonElement>('button[role="menuitem"]:not(:disabled)')];
        if (items.length === 0) return;
        event.preventDefault();
        event.stopPropagation();
        const currentIndex = items.indexOf(document.activeElement as HTMLButtonElement);
        let nextIndex = 0;
        if (event.key === 'ArrowDown') {
          nextIndex = currentIndex < 0 ? 0 : (currentIndex + 1) % items.length;
        } else if (event.key === 'ArrowUp') {
          nextIndex = currentIndex < 0 ? items.length - 1 : (currentIndex - 1 + items.length) % items.length;
        } else if (event.key === 'End') {
          nextIndex = items.length - 1;
        }
        items[nextIndex]?.focus({ preventScroll: true });
      }
    };
    const handleWindowBlur = () => setContextMenu(null);
    document.addEventListener('mousedown', handleMouseDown);
    document.addEventListener('keydown', handleKeyDown, true);
    window.addEventListener('blur', handleWindowBlur);
    return () => {
      document.removeEventListener('mousedown', handleMouseDown);
      document.removeEventListener('keydown', handleKeyDown, true);
      window.removeEventListener('blur', handleWindowBlur);
    };
  }, [contextMenu, tabs]);

  // Focus first enabled item when right-click context menu opens.
  useEffect(() => {
    if (!contextMenu) return;
    const firstItem = contextMenuRef.current?.querySelector<HTMLButtonElement>(
      'button[role="menuitem"]:not(:disabled)',
    );
    firstItem?.focus({ preventScroll: true });
  }, [contextMenu]);

  const focusAndSelectIndex = useCallback(
    (index: number) => {
      const target = tabs[index];
      if (!target) return;
      onSelectTab(target.id);
      tabButtonRefs.current[index]?.focus();
    },
    [onSelectTab, tabs],
  );

  const handleCloseClick = (event: MouseEvent<HTMLButtonElement>, tabId: string) => {
    event.stopPropagation();
    if (!onCloseTab) return;
    const wrapEl = event.currentTarget.closest('.session-tab-wrap');
    const measuredWidth = wrapEl ? wrapEl.getBoundingClientRect().width : null;
    freeze(measuredWidth);
    onCloseTab(tabId);
  };

  const handleTabMouseDown = (event: MouseEvent<HTMLButtonElement>, tab: SessionTabItem) => {
    if (event.button !== 1) return;
    if (!onCloseTab || tab.closable === false) return;
    event.preventDefault();
    event.stopPropagation();
    middleClosedRef.current = tab.id;
    const wrapEl = event.currentTarget.closest('.session-tab-wrap');
    const measuredWidth = wrapEl ? wrapEl.getBoundingClientRect().width : null;
    freeze(measuredWidth);
    onCloseTab(tab.id);
  };

  const handleTabAuxClick = (event: MouseEvent<HTMLButtonElement>, tab: SessionTabItem) => {
    if (event.button !== 1) return;
    if (middleClosedRef.current === tab.id) {
      middleClosedRef.current = null;
      return;
    }
    if (!onCloseTab || tab.closable === false) return;
    event.preventDefault();
    event.stopPropagation();
    const wrapEl = event.currentTarget.closest('.session-tab-wrap');
    const measuredWidth = wrapEl ? wrapEl.getBoundingClientRect().width : null;
    freeze(measuredWidth);
    onCloseTab(tab.id);
  };

  const handleTabContextMenu = (event: MouseEvent<HTMLDivElement>, tab: SessionTabItem) => {
    if (!hasContextMenuActions) return;
    event.preventDefault();
    event.stopPropagation();
    setOverflowOpen(false);
    contextTriggerTabIdRef.current = tab.id;
    const rect = event.currentTarget.getBoundingClientRect();
    setContextMenu({
      tabId: tab.id,
      anchorCol: snapAnchorColumn(event.clientX, rect.left),
    });
  };

  const handleStripWheel = (event: WheelEvent<HTMLDivElement>) => {
    const el = stripRef.current;
    if (!el || !overflow.hasOverflow) return;
    if (Math.abs(event.deltaY) > Math.abs(event.deltaX) && event.deltaY !== 0) {
      el.scrollLeft += event.deltaY;
      measureOverflow();
    }
  };

  const handleScrollStrip = (direction: -1 | 1) => {
    const el = stripRef.current;
    if (!el) return;
    const step = Math.max(160, Math.round(el.clientWidth * 0.7)) * direction;
    if (typeof el.scrollBy === 'function') {
      el.scrollBy({ left: step, behavior: 'smooth' });
    } else {
      el.scrollLeft += step;
    }
    measureOverflow();
  };

  const handleTabKeyDown = (event: KeyboardEvent<HTMLButtonElement>, index: number, tab: SessionTabItem) => {
    if (event.nativeEvent.isComposing) return;
    if (event.key === 'ArrowRight') {
      event.preventDefault();
      if (tabs.length > 0) focusAndSelectIndex((index + 1) % tabs.length);
      return;
    }
    if (event.key === 'ArrowLeft') {
      event.preventDefault();
      if (tabs.length > 0) focusAndSelectIndex((index - 1 + tabs.length) % tabs.length);
      return;
    }
    if (event.key === 'Home') {
      event.preventDefault();
      if (tabs.length > 0) focusAndSelectIndex(0);
      return;
    }
    if (event.key === 'End') {
      event.preventDefault();
      if (tabs.length > 0) focusAndSelectIndex(tabs.length - 1);
      return;
    }
    if (event.key === 'Delete' && onCloseTab && tab.closable !== false) {
      event.preventDefault();
      unfreezeNow();
      const nextIndex = index + 1 < tabs.length ? index + 1 : index - 1;
      if (nextIndex >= 0 && tabs[nextIndex]) {
        tabButtonRefs.current[nextIndex]?.focus();
      }
      onCloseTab(tab.id);
    }
  };

  const handleSearchKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.nativeEvent.isComposing) return;
    if (event.key === 'Enter' && filteredTabs.length > 0) {
      event.preventDefault();
      onSelectTab(filteredTabs[0].id);
      setOverflowOpen(false);
    }
  };

  const showBulkFooter = Boolean(onCloseIdleTabs || onCloseOtherTabs);

  const overflowPopover = overflowOpen && showOverflowTrigger && typeof document !== 'undefined'
    ? createPortal(
        <div
          ref={overflowMenuRef}
          id={overflowMenuId}
          className="session-tab-overflow-menu"
          role="dialog"
          aria-label="已打开会话列表"
          data-no-window-drag="true"
        >
          <div className="session-tab-overflow-header">
            <span>已打开会话</span>
            <span>
              {filteredTabs.length !== tabs.length
                ? `${filteredTabs.length} / ${tabs.length}`
                : tabs.length}
            </span>
          </div>

          <div className="session-tab-overflow-search">
            <Search size={13} strokeWidth={1.75} className="session-tab-overflow-search-icon" aria-hidden="true" />
            <input
              ref={searchInputRef}
              type="search"
              className="session-tab-overflow-search-input"
              aria-label="搜索已打开会话"
              placeholder="搜索已打开会话、项目、主控或 ID…"
              value={searchQuery}
              onChange={event => setSearchQuery(event.target.value)}
              onKeyDown={handleSearchKeyDown}
            />
            {searchQuery && (
              <button
                type="button"
                className="session-tab-overflow-search-clear"
                aria-label="清除搜索"
                onClick={() => {
                  setSearchQuery('');
                  searchInputRef.current?.focus();
                }}
              >
                <X size={12} strokeWidth={1.75} aria-hidden="true" />
              </button>
            )}
          </div>

          {hasActiveOrAttentionTabs && (
            <div className="session-tab-overflow-filters" role="group" aria-label="按状态筛选会话">
              <button
                type="button"
                className="session-tab-filter-pill"
                aria-pressed={effectiveStatusFilter === 'all'}
                data-active={effectiveStatusFilter === 'all' ? 'true' : undefined}
                onClick={() => setStatusFilter('all')}
              >
                <span>全部</span>
                <span className="session-tab-filter-count">{tabs.length}</span>
              </button>
              <button
                type="button"
                className="session-tab-filter-pill"
                data-status="working"
                aria-pressed={effectiveStatusFilter === 'working'}
                data-active={effectiveStatusFilter === 'working' ? 'true' : undefined}
                onClick={() => setStatusFilter('working')}
              >
                <span>进行中</span>
                <span className="session-tab-filter-count">{workingCount}</span>
              </button>
              <button
                type="button"
                className="session-tab-filter-pill"
                data-status="needs_you"
                aria-pressed={effectiveStatusFilter === 'needs_you'}
                data-active={effectiveStatusFilter === 'needs_you' ? 'true' : undefined}
                onClick={() => setStatusFilter('needs_you')}
              >
                <span>待处理</span>
                <span className="session-tab-filter-count">{needsYouCount}</span>
              </button>
            </div>
          )}

          <div className="session-tab-overflow-list">
            {filteredTabs.length === 0 ? (
              <div className="session-tab-overflow-empty">没有匹配的已打开会话</div>
            ) : (
              filteredTabs.map(tab => {
                const isActive = tab.id === activeTabId;
                const isClosable = Boolean(onCloseTab) && tab.closable !== false;
                const status = tab.status ?? 'idle';
                const project = tab.projectName?.trim();
                const showProjectMeta = Boolean(project) &&
                  project!.toLocaleLowerCase() !== tab.title.trim().toLocaleLowerCase();
                const coordinatorMeta = tab.coordinatorLabel?.trim() || null;
                const metaLine = [showProjectMeta ? project : null, coordinatorMeta]
                  .filter(Boolean)
                  .join(' · ');

                return (
                  <div
                    key={tab.id}
                    className="session-tab-overflow-row"
                    data-active={isActive ? 'true' : undefined}
                    data-pinned={tab.pinned ? 'true' : undefined}
                  >
                    <button
                      type="button"
                      className="session-tab-overflow-item"
                      aria-current={isActive ? 'true' : undefined}
                      onClick={() => {
                        onSelectTab(tab.id);
                        setOverflowOpen(false);
                      }}
                    >
                      {renderTabLeading(tab, status)}
                      <span className="session-tab-overflow-copy">
                        <span className="session-tab-overflow-title-row">
                          <span className="session-tab-overflow-title">{tab.title}</span>
                          {tab.pinned && (
                            <Pin size={11} strokeWidth={1.75} className="session-tab-pin-badge" aria-hidden="true" />
                          )}
                        </span>
                        {metaLine && (
                          <span className="session-tab-overflow-project">{metaLine}</span>
                        )}
                      </span>
                      {isActive && (
                        <Check size={14} strokeWidth={1.75} className="session-tab-overflow-check" aria-hidden="true" />
                      )}
                    </button>
                    {isClosable && (
                      <button
                        type="button"
                        className="session-tab-overflow-close"
                        aria-label={`从列表关闭标签 ${tab.title}`}
                        title={`关闭标签 ${tab.title}`}
                        onClick={event => {
                          event.stopPropagation();
                          onCloseTab?.(tab.id);
                        }}
                      >
                        <X size={12} strokeWidth={1.75} aria-hidden="true" />
                      </button>
                    )}
                  </div>
                );
              })
            )}
          </div>

          {showBulkFooter && (
            <div className="session-tab-overflow-footer">
              {onCloseIdleTabs && (
                <button
                  type="button"
                  className="session-tab-bulk-btn"
                  disabled={!hasClosableIdleTabs}
                  onClick={() => {
                    setOverflowOpen(false);
                    onCloseIdleTabs();
                  }}
                >
                  <ListX size={13} strokeWidth={1.75} aria-hidden="true" />
                  <span>关闭空闲</span>
                </button>
              )}
              {onCloseOtherTabs && (
                <button
                  type="button"
                  className="session-tab-bulk-btn"
                  disabled={!canCloseOtherForActive}
                  onClick={() => {
                    if (!activeTabId) return;
                    setOverflowOpen(false);
                    onCloseOtherTabs(activeTabId);
                  }}
                >
                  <CircleX size={13} strokeWidth={1.75} aria-hidden="true" />
                  <span>关闭其他</span>
                </button>
              )}
            </div>
          )}
        </div>,
        document.body,
      )
    : null;

  const hasContextGroup1 = Boolean(
    onPinTab || onRenameTab || onCopyTabId || onForkTab || onExportTab,
  );
  const hasContextGroup2 = Boolean(
    onCloseTab || onCloseOtherTabs || onCloseTabsToRight || onCloseIdleTabs,
  );

  const contextMenuPopover = contextMenu && contextTab && hasContextMenuActions && typeof document !== 'undefined'
    ? createPortal(
        <div
          ref={contextMenuRef}
          className="menu session-tab-context-menu"
          role="menu"
          aria-label={`${contextTab.title} 标签操作`}
          data-anchor-col={contextMenu.anchorCol}
          data-no-window-drag="true"
        >
          {onPinTab && (
            <button
              type="button"
              role="menuitem"
              className="menu-item"
              onClick={() => {
                setContextMenu(null);
                onPinTab(contextTab.id, !contextTab.pinned);
              }}
            >
              {contextTab.pinned ? (
                <PinOff size={14} strokeWidth={1.75} aria-hidden="true" />
              ) : (
                <Pin size={14} strokeWidth={1.75} aria-hidden="true" />
              )}
              <span>{contextTab.pinned ? '取消置顶' : '置顶'}</span>
            </button>
          )}
          {onRenameTab && (
            <button
              type="button"
              role="menuitem"
              className="menu-item"
              onClick={() => {
                setContextMenu(null);
                onRenameTab(contextTab.id);
              }}
            >
              <PencilLine size={14} strokeWidth={1.75} aria-hidden="true" />
              <span>重命名</span>
            </button>
          )}
          {onCopyTabId && (
            <button
              type="button"
              role="menuitem"
              className="menu-item"
              onClick={() => {
                setContextMenu(null);
                onCopyTabId(contextTab.id);
              }}
            >
              <Copy size={14} strokeWidth={1.75} aria-hidden="true" />
              <span>复制对话 ID</span>
            </button>
          )}
          {onForkTab && (
            <button
              type="button"
              role="menuitem"
              className="menu-item"
              onClick={() => {
                setContextMenu(null);
                onForkTab(contextTab.id);
              }}
            >
              <GitFork size={14} strokeWidth={1.75} aria-hidden="true" />
              <span>从此对话新建分支</span>
            </button>
          )}
          {onExportTab && (
            <button
              type="button"
              role="menuitem"
              className="menu-item"
              onClick={() => {
                setContextMenu(null);
                onExportTab(contextTab.id);
              }}
            >
              <Download size={14} strokeWidth={1.75} aria-hidden="true" />
              <span>导出 Markdown</span>
            </button>
          )}

          {hasContextGroup1 && hasContextGroup2 && <hr className="menu-separator" />}

          {onCloseTab && (
            <button
              type="button"
              role="menuitem"
              className="menu-item"
              disabled={contextTab.closable === false}
              onClick={() => {
                setContextMenu(null);
                onCloseTab(contextTab.id);
              }}
            >
              <X size={14} strokeWidth={1.75} aria-hidden="true" />
              <span>关闭标签</span>
            </button>
          )}
          {onCloseOtherTabs && (
            <button
              type="button"
              role="menuitem"
              className="menu-item"
              disabled={!tabs.some(tab => tab.id !== contextTab.id && tab.closable !== false && !tab.pinned)}
              onClick={() => {
                setContextMenu(null);
                onCloseOtherTabs(contextTab.id);
              }}
            >
              <CircleX size={14} strokeWidth={1.75} aria-hidden="true" />
              <span>关闭其他标签</span>
            </button>
          )}
          {onCloseTabsToRight && (
            <button
              type="button"
              role="menuitem"
              className="menu-item"
              disabled={!tabs.slice(contextTabIndex + 1).some(tab => tab.closable !== false && !tab.pinned)}
              onClick={() => {
                setContextMenu(null);
                onCloseTabsToRight(contextTab.id);
              }}
            >
              <ArrowRightToLine size={14} strokeWidth={1.75} aria-hidden="true" />
              <span>关闭右侧标签</span>
            </button>
          )}
          {onCloseIdleTabs && (
            <button
              type="button"
              role="menuitem"
              className="menu-item"
              disabled={!hasClosableIdleTabs}
              onClick={() => {
                setContextMenu(null);
                onCloseIdleTabs();
              }}
            >
              <ListX size={14} strokeWidth={1.75} aria-hidden="true" />
              <span>关闭空闲标签</span>
            </button>
          )}
        </div>,
        document.body,
      )
    : null;

  return (
    <div ref={shellRef} className="session-tab-strip-shell">
      {overflow.canScrollLeft && (
        <button
          type="button"
          className="session-tab-scroll-btn"
          data-direction="left"
          data-no-window-drag="true"
          aria-label="向左滚动标签"
          title="向左滚动标签"
          onClick={() => handleScrollStrip(-1)}
        >
          <ChevronLeft size={14} strokeWidth={1.75} aria-hidden="true" />
        </button>
      )}

      <div
        ref={stripRef}
        className="session-tab-strip"
        role="tablist"
        aria-label="已打开会话"
        data-close-frozen={closeFrozen ? 'true' : undefined}
        data-close-width={closeFrozen && frozenWidthStep ? frozenWidthStep : undefined}
        data-overflow-left={overflow.canScrollLeft ? 'true' : undefined}
        data-overflow-right={overflow.canScrollRight ? 'true' : undefined}
        onMouseLeave={unfreezeNow}
        onScroll={() => {
          measureOverflow();
          if (contextMenu) setContextMenu(null);
        }}
        onWheel={handleStripWheel}
      >
        {tabs.map((tab, index) => {
          const isActive = tab.id === activeTabId;
          const isClosable = Boolean(onCloseTab) && tab.closable !== false;
          const status = tab.status ?? 'idle';
          const tabIndex = isActive || (activeIndex < 0 && index === 0) ? 0 : -1;
          const showProject = shouldShowProjectTag(tab);
          const coordinatorText = tab.coordinatorLabel?.trim() || tab.coordinatorRuntime?.trim() || null;
          const tooltip = [
            tab.title,
            tab.projectName ? `项目：${tab.projectName}` : null,
            coordinatorText ? `主控：${coordinatorText}` : null,
            tab.pinned ? '已置顶' : null,
            STATUS_LABEL[status],
            tab.conversationId ? `ID：${tab.conversationId}` : null,
          ]
            .filter(Boolean)
            .join(' · ');

          return (
            <div
              key={tab.id}
              ref={el => {
                tabWrapRefs.current[index] = el;
              }}
              className="session-tab-wrap"
              data-active={isActive ? 'true' : undefined}
              data-pinned={tab.pinned ? 'true' : undefined}
              data-status={status}
              data-tab-id={tab.id}
              onContextMenu={event => handleTabContextMenu(event, tab)}
            >
              <button
                ref={el => {
                  tabButtonRefs.current[index] = el;
                }}
                id={`${idPrefix}-tab-${tab.id}`}
                type="button"
                role="tab"
                className="session-tab"
                aria-selected={isActive}
                tabIndex={tabIndex}
                title={tooltip}
                onClick={() => onSelectTab(tab.id)}
                onMouseDown={event => handleTabMouseDown(event, tab)}
                onAuxClick={event => handleTabAuxClick(event, tab)}
                onKeyDown={event => handleTabKeyDown(event, index, tab)}
              >
                {renderTabLeading(tab, status)}
                <span className="session-tab-title">{tab.title}</span>
                {tab.pinned && (
                  <Pin size={11} strokeWidth={1.75} className="session-tab-pin-badge" aria-hidden="true" />
                )}
                {showProject && tab.projectName && (
                  <span className="session-tab-project">{tab.projectName}</span>
                )}
              </button>
              {isClosable && (
                <button
                  type="button"
                  className="session-tab-close"
                  tabIndex={-1}
                  aria-label={`关闭标签 ${tab.title}`}
                  title={`关闭标签 ${tab.title}`}
                  onClick={event => handleCloseClick(event, tab.id)}
                >
                  <X size={12} strokeWidth={1.75} aria-hidden="true" />
                </button>
              )}
            </div>
          );
        })}
      </div>

      {overflow.canScrollRight && (
        <button
          type="button"
          className="session-tab-scroll-btn"
          data-direction="right"
          data-no-window-drag="true"
          aria-label="向右滚动标签"
          title="向右滚动标签"
          onClick={() => handleScrollStrip(1)}
        >
          <ChevronRight size={14} strokeWidth={1.75} aria-hidden="true" />
        </button>
      )}

      {showOverflowTrigger && (
        <button
          ref={overflowTriggerRef}
          type="button"
          className="session-tab-overflow-btn"
          aria-label={`全部已打开会话（共 ${tabs.length} 个）`}
          aria-haspopup="dialog"
          aria-expanded={overflowOpen}
          aria-controls={overflowMenuId}
          title={`管理全部 ${tabs.length} 个会话标签`}
          onClick={() => {
            setContextMenu(null);
            setOverflowOpen(open => !open);
          }}
        >
          <span className="session-tab-overflow-count">{tabs.length}</span>
          <ChevronDown size={13} strokeWidth={1.75} aria-hidden="true" />
        </button>
      )}

      {onNewTab && (
        <button
          type="button"
          className="session-tab-new"
          aria-label={newTabLabel}
          title={newTabLabel}
          onClick={onNewTab}
        >
          <Plus size={16} strokeWidth={1.75} aria-hidden="true" />
        </button>
      )}

      {overflowPopover}
      {contextMenuPopover}
    </div>
  );
}

export default SessionTabStrip;

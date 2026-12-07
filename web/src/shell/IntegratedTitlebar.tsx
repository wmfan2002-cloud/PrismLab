import {
  useCallback,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type MouseEvent,
  type ReactNode,
} from 'react';
import { Copy, Minus, PanelLeftClose, PanelLeftOpen, Square, X } from 'lucide-react';
import { Prism } from '../ui';
import {
  getDesktopCapabilities,
  getDesktopMaximizedState,
  getDesktopSnapMaximizeState,
  invokeWindowControl,
  isTauriDesktop,
  listenDesktopEvent,
  setDesktopSnapMaximizeRect,
  subscribeDesktopCapabilities,
} from './desktopBridge';
import { SessionTabStrip, type SessionTabStripProps } from './SessionTabStrip';

export const DESKTOP_TITLEBAR_READY = 'prismlab:desktop-titlebar-ready';
export const DESKTOP_WINDOW_STATE_EVENT = 'prismlab:window-state';
export const DESKTOP_SNAP_LAYOUTS_READY = 'prismlab:snap-layouts-ready';
export const DESKTOP_SNAP_MAXIMIZE_STATE_EVENT = 'prismlab:snap-maximize-state';

export type DesktopResizeDirection =
  | 'East'
  | 'North'
  | 'NorthEast'
  | 'NorthWest'
  | 'South'
  | 'SouthEast'
  | 'SouthWest'
  | 'West';

export type DesktopWindowControls = {
  minimize: () => Promise<void> | void;
  toggleMaximize: () => Promise<boolean | void> | boolean | void;
  close: () => Promise<void> | void;
  startDragging: () => Promise<void> | void;
  startResizeDragging?: (direction: DesktopResizeDirection) => Promise<void> | void;
  isMaximized: () => Promise<boolean> | boolean;
};

export type SnapMaximizeRect = {
  x: number;
  y: number;
  width: number;
  height: number;
};

export type DesktopSnapLayoutsBridge = {
  setMaximizeRect: (rect: SnapMaximizeRect | null) => void;
  resetMaximizeRect?: () => void;
  read?: () => unknown;
};

export type DesktopSnapMaximizeState = {
  hovered: boolean;
  pressed: boolean;
};

declare global {
  interface Window {
    __PRISMLAB_DESKTOP_TITLEBAR_AVAILABLE__?: boolean;
    __PRISMLAB_WINDOW_CONTROLS__?: DesktopWindowControls;
    __PRISMLAB_WINDOW_MAXIMIZED__?: boolean;
    __PRISMLAB_SNAP_LAYOUTS__?: DesktopSnapLayoutsBridge;
    __PRISMLAB_SNAP_MAXIMIZE_STATE__?: DesktopSnapMaximizeState;
  }
}

function getSnapLayoutsBridge(): DesktopSnapLayoutsBridge | null {
  if (typeof window === 'undefined') return null;
  const bridge = window.__PRISMLAB_SNAP_LAYOUTS__;
  if (!bridge || typeof bridge.setMaximizeRect !== 'function') return null;
  return bridge;
}

function measureSnapMaximizeRect(button: HTMLButtonElement | null): SnapMaximizeRect | null {
  if (typeof window === 'undefined' || typeof document === 'undefined') return null;
  if (!button || !button.isConnected || button.disabled || document.fullscreenElement) return null;
  const scale = window.devicePixelRatio;
  if (!Number.isFinite(scale) || scale <= 0) return null;
  const bounds = button.getBoundingClientRect();
  if (bounds.width <= 0 || bounds.height <= 0) return null;
  const computed = window.getComputedStyle(button);
  if (computed.visibility !== 'visible' || computed.display === 'none') return null;
  if (typeof document.elementFromPoint === 'function') {
    const centerX = bounds.x + bounds.width / 2;
    const centerY = bounds.y + bounds.height / 2;
    const target = document.elementFromPoint(centerX, centerY);
    if (target && !button.contains(target)) return null;
    if (
      !target
      && (centerX < 0 || centerY < 0 || centerX > window.innerWidth || centerY > window.innerHeight)
    ) {
      return null;
    }
  }
  const rect: SnapMaximizeRect = {
    x: bounds.x * scale,
    y: bounds.y * scale,
    width: bounds.width * scale,
    height: bounds.height * scale,
  };
  if (
    !Number.isFinite(rect.x)
    || !Number.isFinite(rect.y)
    || !Number.isFinite(rect.width)
    || !Number.isFinite(rect.height)
    || rect.width <= 0
    || rect.height <= 0
  ) {
    return null;
  }
  return rect;
}

const BRIDGE_WINDOW_CONTROLS: DesktopWindowControls = Object.freeze({
  minimize: () => invokeWindowControl('minimize').then(() => undefined),
  toggleMaximize: () => invokeWindowControl('toggleMaximize') as Promise<boolean | void>,
  close: () => invokeWindowControl('close').then(() => undefined),
  startDragging: () => invokeWindowControl('startDragging').then(() => undefined),
  startResizeDragging: (direction: DesktopResizeDirection) =>
    invokeWindowControl('startResizeDragging', direction).then(() => undefined),
  isMaximized: () => invokeWindowControl('isMaximized') as Promise<boolean>,
});

export function isDesktopTitlebarAvailable(): boolean {
  if (typeof window === 'undefined') return false;
  if (isTauriDesktop() && getDesktopCapabilities().titlebar) return true;
  return (
    window.__PRISMLAB_DESKTOP_TITLEBAR_AVAILABLE__ === true
    && Boolean(window.__PRISMLAB_WINDOW_CONTROLS__)
  );
}

function subscribeTitlebarReady(listener: () => void): () => void {
  if (typeof window === 'undefined') return () => {};
  window.addEventListener(DESKTOP_TITLEBAR_READY, listener);
  const unsubCaps = subscribeDesktopCapabilities(listener);
  return () => {
    window.removeEventListener(DESKTOP_TITLEBAR_READY, listener);
    unsubCaps();
  };
}

export function useNativeDesktopControls(
  override?: DesktopWindowControls | null,
): DesktopWindowControls | null {
  const ready = useSyncExternalStore(
    subscribeTitlebarReady,
    isDesktopTitlebarAvailable,
    () => false,
  );
  if (override) return override;
  if (!ready || typeof window === 'undefined') return null;
  if (window.__PRISMLAB_WINDOW_CONTROLS__) return window.__PRISMLAB_WINDOW_CONTROLS__;
  if (isTauriDesktop() && getDesktopCapabilities().titlebar) return BRIDGE_WINDOW_CONTROLS;
  return null;
}

export const INTERACTIVE_DRAG_GUARD = [
  'button',
  'a[href]',
  'input',
  'textarea',
  'select',
  'summary',
  '[role="button"]',
  '[role="tab"]',
  '[role="menuitem"]',
  '[contenteditable=""]',
  '[contenteditable="true"]',
  '[data-no-window-drag="true"]',
].join(', ');

export function isInteractiveTitlebarTarget(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  return Boolean(target.closest(INTERACTIVE_DRAG_GUARD));
}

const DOUBLE_CLICK_WINDOW_MS = 340;
const DOUBLE_CLICK_SLOP_PX = 6;

export function useDesktopDragRegion(desktopControls: DesktopWindowControls | null) {
  const lastPrimaryDownRef = useRef<{ time: number; x: number; y: number } | null>(null);
  const lastToggleAtRef = useRef<number>(0);

  const toggleMaximizeFromChrome = useCallback(
    (onMaximizedChange?: (next: boolean) => void) => {
      if (!desktopControls) return;
      const now = Date.now();
      if (now - lastToggleAtRef.current < 160) return;
      lastToggleAtRef.current = now;
      try {
        Promise.resolve(desktopControls.toggleMaximize())
          .then(next => {
            if (typeof next === 'boolean') onMaximizedChange?.(next);
          })
          .catch(() => {});
      } catch {
        /* Ignore transient native toggle errors cleanly. */
      }
    },
    [desktopControls],
  );

  const createDragHandlers = useCallback(
    (onMaximizedChange?: (next: boolean) => void) => ({
      onMouseDown: (event: MouseEvent<HTMLElement>) => {
        if (!desktopControls || event.button !== 0) return;
        if (isInteractiveTitlebarTarget(event.target)) return;

        const now = Date.now();
        const prev = lastPrimaryDownRef.current;
        const isSyntheticOrNativeDoublePress =
          event.detail >= 2
          || (prev !== null
            && now - prev.time > 15
            && now - prev.time <= DOUBLE_CLICK_WINDOW_MS
            && Math.abs(event.screenX - prev.x) <= DOUBLE_CLICK_SLOP_PX
            && Math.abs(event.screenY - prev.y) <= DOUBLE_CLICK_SLOP_PX);

        if (isSyntheticOrNativeDoublePress) {
          lastPrimaryDownRef.current = null;
          toggleMaximizeFromChrome(onMaximizedChange);
          return;
        }

        lastPrimaryDownRef.current = { time: now, x: event.screenX, y: event.screenY };
        try {
          void desktopControls.startDragging();
        } catch {
          /* Ignore transient native drag errors cleanly. */
        }
      },
      onDoubleClick: (event: MouseEvent<HTMLElement>) => {
        if (!desktopControls) return;
        if (isInteractiveTitlebarTarget(event.target)) return;
        lastPrimaryDownRef.current = null;
        toggleMaximizeFromChrome(onMaximizedChange);
      },
    }),
    [desktopControls, toggleMaximizeFromChrome],
  );

  return { toggleMaximizeFromChrome, createDragHandlers };
}

const RESIZE_HANDLES: ReadonlyArray<{
  direction: DesktopResizeDirection;
  edge: string;
}> = [
  { direction: 'North', edge: 'n' },
  { direction: 'South', edge: 's' },
  { direction: 'West', edge: 'w' },
  { direction: 'East', edge: 'e' },
  { direction: 'NorthWest', edge: 'nw' },
  { direction: 'NorthEast', edge: 'ne' },
  { direction: 'SouthWest', edge: 'sw' },
  { direction: 'SouthEast', edge: 'se' },
];

export type IntegratedTitlebarProps = {
  /** Left zone controls (breadcrumb / workspace chip / custom triggers). */
  leftSlot?: ReactNode;
  /** Center custom slot; overrides `tabStripProps` when supplied. */
  centerSlot?: ReactNode;
  /** Session tab strip configuration rendered in the center zone by default. */
  tabStripProps?: SessionTabStripProps;
  /** Right zone utility slot rendered before desktop window controls. */
  rightSlot?: ReactNode;
  /** Show compact PrismLab mark in the left zone (defaults true unless omitted explicitly). */
  showBrand?: boolean;
  brandLabel?: string;
  projectTitle?: string | null;
  sidebarCollapsed?: boolean;
  onToggleSidebar?: () => void;
  /** Optional explicit bridge override (primarily for unit testing). */
  desktopControlsOverride?: DesktopWindowControls | null;
  ariaLabel?: string;
};

/**
 * Unified `var(--topbar-height, 44px)` window titlebar + session tab strip (UI-1).
 * Gracefully omits desktop min/max/close chrome and drag behavior on ordinary Web/smoke sessions.
 */
export function IntegratedTitlebar({
  leftSlot,
  centerSlot,
  tabStripProps,
  rightSlot,
  showBrand = true,
  brandLabel = 'PrismLab',
  projectTitle,
  sidebarCollapsed = false,
  onToggleSidebar,
  desktopControlsOverride,
  ariaLabel = '工作台顶栏',
}: IntegratedTitlebarProps) {
  const desktopControls = useNativeDesktopControls(desktopControlsOverride);
  const desktopMode = Boolean(desktopControls);
  const snapLayoutsCap = useSyncExternalStore(
    subscribeDesktopCapabilities,
    () => getDesktopCapabilities().snapLayouts,
    () => false,
  );
  const titlebarRef = useRef<HTMLElement | null>(null);
  const maximizeButtonRef = useRef<HTMLButtonElement | null>(null);

  const [maximized, setMaximized] = useState<boolean>(() => {
    if (isTauriDesktop()) return getDesktopMaximizedState();
    if (typeof window !== 'undefined' && typeof window.__PRISMLAB_WINDOW_MAXIMIZED__ === 'boolean') {
      return window.__PRISMLAB_WINDOW_MAXIMIZED__;
    }
    return false;
  });

  const [focused, setFocused] = useState<boolean>(() => {
    if (typeof document !== 'undefined' && typeof document.hasFocus === 'function') {
      return document.hasFocus();
    }
    return true;
  });

  const [snapMaximizeState, setSnapMaximizeState] = useState<DesktopSnapMaximizeState>(() => {
    if (isTauriDesktop()) {
      return getDesktopSnapMaximizeState();
    }
    if (typeof window !== 'undefined' && window.__PRISMLAB_SNAP_MAXIMIZE_STATE__) {
      const current = window.__PRISMLAB_SNAP_MAXIMIZE_STATE__;
      return {
        hovered: current.hovered === true,
        pressed: current.pressed === true,
      };
    }
    return { hovered: false, pressed: false };
  });

  useEffect(() => {
    if (!desktopControls) {
      setMaximized(false);
      setFocused(true);
      setSnapMaximizeState({ hovered: false, pressed: false });
      if (typeof document !== 'undefined') {
        delete document.documentElement.dataset.windowFocused;
      }
      return;
    }
    let active = true;
    const syncDocFocus = () => {
      const has = typeof document !== 'undefined' && typeof document.hasFocus === 'function'
        ? document.hasFocus()
        : true;
      setFocused(has);
      if (typeof document !== 'undefined') {
        document.documentElement.dataset.windowFocused = has ? 'true' : 'false';
      }
    };
    syncDocFocus();

    try {
      Promise.resolve(desktopControls.isMaximized())
        .then(value => {
          if (active && typeof value === 'boolean') setMaximized(value);
        })
        .catch(() => {});
    } catch {
      /* Ignore synchronous errors from detached bridge stubs. */
    }

    const applyWindowStateDetail = (detail?: { maximized?: unknown; focused?: unknown } | null) => {
      if (typeof detail?.maximized === 'boolean') {
        setMaximized(detail.maximized);
      }
      if (typeof detail?.focused === 'boolean') {
        setFocused(detail.focused);
        document.documentElement.dataset.windowFocused = detail.focused ? 'true' : 'false';
        if (!detail.focused) {
          setSnapMaximizeState({ hovered: false, pressed: false });
        }
      }
    };
    const handleWindowState = (event: Event) => {
      const custom = event as CustomEvent<{ maximized?: unknown; focused?: unknown }>;
      applyWindowStateDetail(custom.detail);
    };
    const handleFocus = () => {
      setFocused(true);
      document.documentElement.dataset.windowFocused = 'true';
    };
    const handleBlur = () => {
      setFocused(false);
      setSnapMaximizeState({ hovered: false, pressed: false });
      document.documentElement.dataset.windowFocused = 'false';
    };

    const unsubDesktopWindowState = listenDesktopEvent('desktop:window-state', detail => {
      applyWindowStateDetail(detail);
    });
    window.addEventListener(DESKTOP_WINDOW_STATE_EVENT, handleWindowState);
    window.addEventListener('focus', handleFocus);
    window.addEventListener('blur', handleBlur);
    return () => {
      active = false;
      unsubDesktopWindowState();
      window.removeEventListener(DESKTOP_WINDOW_STATE_EVENT, handleWindowState);
      window.removeEventListener('focus', handleFocus);
      window.removeEventListener('blur', handleBlur);
    };
  }, [desktopControls]);

  // Consume native non-client hover/pressed state emitted by Win11 Snap Layouts (visual only).
  useEffect(() => {
    if (!desktopMode || typeof window === 'undefined') {
      setSnapMaximizeState({ hovered: false, pressed: false });
      return;
    }
    const readInitial = isTauriDesktop()
      ? getDesktopSnapMaximizeState()
      : window.__PRISMLAB_SNAP_MAXIMIZE_STATE__;
    if (readInitial) {
      setSnapMaximizeState({
        hovered: readInitial.hovered === true,
        pressed: readInitial.pressed === true,
      });
    }
    const applySnapState = (detail?: Partial<DesktopSnapMaximizeState> | null) => {
      setSnapMaximizeState({
        hovered: detail?.hovered === true,
        pressed: detail?.pressed === true,
      });
    };
    const handleSnapMaximizeState = (event: Event) => {
      const custom = event as CustomEvent<Partial<DesktopSnapMaximizeState> | null | undefined>;
      applySnapState(custom.detail);
    };
    const unsubDesktopSnapState = listenDesktopEvent('desktop:snap-maximize-state', detail => {
      applySnapState(detail);
    });
    window.addEventListener(DESKTOP_SNAP_MAXIMIZE_STATE_EVENT, handleSnapMaximizeState);
    return () => {
      unsubDesktopSnapState();
      window.removeEventListener(DESKTOP_SNAP_MAXIMIZE_STATE_EVENT, handleSnapMaximizeState);
      setSnapMaximizeState({ hovered: false, pressed: false });
    };
  }, [desktopMode]);

  // Synchronize physical maximize button bounds with the desktop Snap Layouts bridge on mount/resize/DPI/layout changes.
  useEffect(() => {
    if (typeof window === 'undefined' || typeof document === 'undefined') return;
    const pushSnapRectIpc = (rect: SnapMaximizeRect | null, enabled: boolean) => {
      if (!isTauriDesktop() || !getDesktopCapabilities().snapLayouts) return;
      const scale = window.devicePixelRatio;
      if (!Number.isFinite(scale) || scale <= 0) return;
      const viewportWidth = window.innerWidth * scale;
      const viewportHeight = window.innerHeight * scale;
      if (
        !Number.isFinite(viewportWidth)
        || !Number.isFinite(viewportHeight)
        || viewportWidth <= 0
        || viewportHeight <= 0
      ) {
        return;
      }
      setDesktopSnapMaximizeRect({
        enabled,
        rect,
        viewportWidth,
        viewportHeight,
        scale,
      });
    };

    if (!desktopMode) {
      pushSnapRectIpc(null, false);
      try {
        const bridge = getSnapLayoutsBridge();
        if (bridge) {
          if (typeof bridge.resetMaximizeRect === 'function') bridge.resetMaximizeRect();
          else bridge.setMaximizeRect(null);
        }
      } catch {
        /* Silently degrade when desktop Snap bridge is absent or detached. */
      }
      return;
    }

    let frameId: number | null = null;
    let disposed = false;
    let dpiMediaQuery: MediaQueryList | null = null;

    const syncMaximizeRectNow = () => {
      if (disposed) return;
      const rect = measureSnapMaximizeRect(maximizeButtonRef.current);
      pushSnapRectIpc(rect, rect !== null);
      const bridge = getSnapLayoutsBridge();
      if (!bridge) return;
      try {
        bridge.setMaximizeRect(rect);
      } catch {
        /* Silently ignore invalid transient geometry or unavailable bridge. */
      }
    };

    const scheduleSync = () => {
      if (disposed) return;
      if (typeof window.requestAnimationFrame !== 'function') {
        syncMaximizeRectNow();
        return;
      }
      if (frameId !== null) window.cancelAnimationFrame(frameId);
      frameId = window.requestAnimationFrame(() => {
        frameId = null;
        syncMaximizeRectNow();
      });
    };

    const detachDpiListener = () => {
      if (!dpiMediaQuery) return;
      if (typeof dpiMediaQuery.removeEventListener === 'function') {
        dpiMediaQuery.removeEventListener('change', handleDpiChange);
      } else if (typeof dpiMediaQuery.removeListener === 'function') {
        dpiMediaQuery.removeListener(handleDpiChange);
      }
      dpiMediaQuery = null;
    };

    const attachDpiListener = () => {
      detachDpiListener();
      if (disposed || typeof window.matchMedia !== 'function') return;
      const dpr = window.devicePixelRatio;
      if (!Number.isFinite(dpr) || dpr <= 0) return;
      try {
        let query = window.matchMedia(`(resolution: ${dpr}dppx)`);
        if (!query.matches) {
          const minDpr = Math.max(0.25, Number((dpr - 0.001).toFixed(4)));
          const maxDpr = Number((dpr + 0.001).toFixed(4));
          query = window.matchMedia(`(min-resolution: ${minDpr}dppx) and (max-resolution: ${maxDpr}dppx)`);
        }
        dpiMediaQuery = query;
        if (typeof query.addEventListener === 'function') {
          query.addEventListener('change', handleDpiChange);
        } else if (typeof query.addListener === 'function') {
          query.addListener(handleDpiChange);
        }
      } catch {
        /* Ignore unsupported resolution media queries cleanly. */
      }
    };

    function handleDpiChange() {
      attachDpiListener();
      scheduleSync();
    }

    const handleSnapReady = () => {
      syncMaximizeRectNow();
    };

    syncMaximizeRectNow();
    scheduleSync();
    attachDpiListener();

    window.addEventListener('resize', scheduleSync);
    window.addEventListener(DESKTOP_SNAP_LAYOUTS_READY, handleSnapReady);
    document.addEventListener('fullscreenchange', scheduleSync);

    const visualViewport = window.visualViewport;
    visualViewport?.addEventListener('resize', scheduleSync);

    let resizeObserver: ResizeObserver | null = null;
    if (typeof ResizeObserver !== 'undefined') {
      resizeObserver = new ResizeObserver(() => {
        scheduleSync();
      });
      if (titlebarRef.current) resizeObserver.observe(titlebarRef.current);
      if (maximizeButtonRef.current) resizeObserver.observe(maximizeButtonRef.current);
    }

    // Re-check occlusion when top-level modals/popovers mount or unmount on document.body.
    let bodyObserver: MutationObserver | null = null;
    if (typeof MutationObserver !== 'undefined' && document.body) {
      bodyObserver = new MutationObserver(() => {
        scheduleSync();
      });
      bodyObserver.observe(document.body, { childList: true, subtree: false });
    }

    return () => {
      disposed = true;
      if (frameId !== null && typeof window.cancelAnimationFrame === 'function') {
        window.cancelAnimationFrame(frameId);
      }
      detachDpiListener();
      window.removeEventListener('resize', scheduleSync);
      window.removeEventListener(DESKTOP_SNAP_LAYOUTS_READY, handleSnapReady);
      document.removeEventListener('fullscreenchange', scheduleSync);
      visualViewport?.removeEventListener('resize', scheduleSync);
      resizeObserver?.disconnect();
      bodyObserver?.disconnect();
      pushSnapRectIpc(null, false);
      try {
        const bridge = getSnapLayoutsBridge();
        if (bridge) {
          if (typeof bridge.resetMaximizeRect === 'function') bridge.resetMaximizeRect();
          else bridge.setMaximizeRect(null);
        }
      } catch {
        /* Ignore teardown errors cleanly. */
      }
    };
  }, [desktopMode, snapLayoutsCap, maximized, sidebarCollapsed, showBrand, projectTitle]);

  const { toggleMaximizeFromChrome, createDragHandlers } = useDesktopDragRegion(desktopControls);
  const dragHandlers = createDragHandlers(setMaximized);

  const handleToggleMaximize = useCallback(() => {
    toggleMaximizeFromChrome(setMaximized);
  }, [toggleMaximizeFromChrome]);

  const handleResizeMouseDown = (
    event: MouseEvent<HTMLDivElement>,
    direction: DesktopResizeDirection,
  ) => {
    if (!desktopControls?.startResizeDragging || event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    try {
      void desktopControls.startResizeDragging(direction);
    } catch {
      /* Ignore transient native resize errors cleanly. */
    }
  };

  const snapHovered = desktopMode && snapMaximizeState.hovered;
  const snapPressed = desktopMode && snapMaximizeState.hovered && snapMaximizeState.pressed;

  return (
    <header
      ref={titlebarRef}
      className="integrated-titlebar"
      aria-label={ariaLabel}
      data-desktop-titlebar={desktopMode ? 'true' : undefined}
      data-maximized={desktopMode && maximized ? 'true' : undefined}
      data-window-focused={desktopMode ? (focused ? 'true' : 'false') : undefined}
      onMouseDown={dragHandlers.onMouseDown}
      onDoubleClick={dragHandlers.onDoubleClick}
    >
      {desktopMode && !maximized && typeof desktopControls?.startResizeDragging === 'function' && (
        <div className="window-resize-frame" data-no-window-drag="true" aria-hidden="true">
          {RESIZE_HANDLES.map(item => (
            <div
              key={item.edge}
              className="window-resize-edge"
              data-edge={item.edge}
              data-no-window-drag="true"
              onMouseDown={event => handleResizeMouseDown(event, item.direction)}
            />
          ))}
        </div>
      )}

      <div className="integrated-titlebar-left">
        {onToggleSidebar && (
          <button
            type="button"
            className="titlebar-icon-btn"
            aria-label={sidebarCollapsed ? '展开侧栏' : '收起侧栏'}
            title={sidebarCollapsed ? '展开侧栏' : '收起侧栏'}
            onClick={onToggleSidebar}
          >
            {sidebarCollapsed ? (
              <PanelLeftOpen size={16} strokeWidth={1.75} aria-hidden="true" />
            ) : (
              <PanelLeftClose size={16} strokeWidth={1.75} aria-hidden="true" />
            )}
          </button>
        )}

        {showBrand && (
          <div className="integrated-titlebar-brand">
            <Prism small />
            <span className="integrated-titlebar-brand-name">{brandLabel}</span>
            {projectTitle && (
              <>
                <span className="integrated-titlebar-sep" aria-hidden="true">/</span>
                <span className="integrated-titlebar-project" title={projectTitle}>
                  {projectTitle}
                </span>
              </>
            )}
          </div>
        )}

        {leftSlot}
      </div>

      <div className="integrated-titlebar-center">
        {centerSlot ?? (tabStripProps ? <SessionTabStrip {...tabStripProps} /> : null)}
        <div
          className="integrated-titlebar-drag-spacer"
          data-testid={desktopMode ? 'titlebar-drag-region' : undefined}
          aria-hidden="true"
        />
      </div>

      {(rightSlot || desktopControls) && (
        <div className="integrated-titlebar-right">
          {rightSlot && <div className="integrated-titlebar-utilities">{rightSlot}</div>}

          {desktopControls && (
            <div className="titlebar-window-controls" role="group" aria-label="窗口控制">
              <button
                type="button"
                className="titlebar-win-btn"
                aria-label="最小化"
                title="最小化"
                onClick={() => {
                  try {
                    void desktopControls.minimize();
                  } catch {
                    /* Ignore transient native window error. */
                  }
                }}
              >
                <Minus size={14} strokeWidth={1.5} aria-hidden="true" />
              </button>
              <button
                ref={maximizeButtonRef}
                type="button"
                className="titlebar-win-btn"
                data-prismlab-snap-maximize="true"
                data-snap-hovered={snapHovered ? 'true' : undefined}
                data-snap-pressed={snapPressed ? 'true' : undefined}
                aria-label={maximized ? '向下还原' : '最大化'}
                title={maximized ? '向下还原' : '最大化'}
                onClick={handleToggleMaximize}
              >
                {maximized ? (
                  <Copy size={12} strokeWidth={1.5} aria-hidden="true" />
                ) : (
                  <Square size={11} strokeWidth={1.5} aria-hidden="true" />
                )}
              </button>
              <button
                type="button"
                className="titlebar-win-btn is-close"
                aria-label="关闭窗口"
                title="关闭窗口"
                onClick={() => {
                  try {
                    void desktopControls.close();
                  } catch {
                    /* Ignore transient native window error. */
                  }
                }}
              >
                <X size={14} strokeWidth={1.5} aria-hidden="true" />
              </button>
            </div>
          )}
        </div>
      )}
    </header>
  );
}

export default IntegratedTitlebar;

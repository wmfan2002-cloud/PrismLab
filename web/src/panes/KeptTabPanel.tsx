import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode, type UIEvent } from 'react';

export interface KeptTabPanelProps {
  /** Stable identifier for the pane (used for `data-pane-id`). */
  paneId: string;
  /** Whether this tab panel is currently active and interactive. */
  active: boolean;
  /** Optional element id for ARIA `aria-controls` linkage from a tab trigger. */
  id?: string;
  /** Optional `aria-labelledby` pointing to the controlling tab element id. */
  labelledBy?: string;
  /** Optional accessible label used when `labelledBy` is omitted. */
  ariaLabel?: string;
  /** Mount children immediately even while inactive (default: `false` for lazy first-visit mount). */
  eager?: boolean;
  /** Optional ARIA role (default: `'tabpanel'`; pass `'none'` to omit the role attribute). */
  role?: 'tabpanel' | 'region' | 'none';
  /** Optional extra CSS classes appended to `.pane-kept-panel`. */
  className?: string;
  /** Optional `data-testid` hook for automated tests. */
  testId?: string;
  /** Panel content; kept mounted once visited so local UI state survives tab switches. */
  children: ReactNode | (() => ReactNode);
}

interface ScrollSnapshot {
  top: number;
  left: number;
}

type InertCapableElement = HTMLElement & { inert: boolean };

function syncInertState(element: HTMLElement, isInert: boolean): void {
  // Set both DOM property and HTML attribute for full browser + React 19 + jsdom parity.
  const target = element as InertCapableElement;
  if ('inert' in target) {
    target.inert = isInert;
  } else {
    Object.defineProperty(target, 'inert', {
      configurable: true,
      writable: true,
      value: isInert,
    });
  }

  if (isInert) {
    element.setAttribute('inert', '');
    const activeElement = element.ownerDocument?.activeElement;
    if (activeElement instanceof HTMLElement && element.contains(activeElement)) {
      activeElement.blur();
    }
  } else {
    element.removeAttribute('inert');
  }
}

/**
 * `KeptTab(inert)` state-preserving tab panel container.
 *
 * - Lazily mounts on first activation (unless `eager` is set) and keeps the subtree mounted
 *   afterwards so scroll offsets, form inputs, expanded trees, and diff selections persist.
 * - When inactive, applies `hidden`, `aria-hidden="true"`, `data-pane-state="inactive"`,
 *   and the DOM `inert` property + attribute so background tabs cannot receive Tab focus,
 *   pointer clicks, or assistive-tech focus.
 */
export function KeptTabPanel({
  paneId,
  active,
  id,
  labelledBy,
  ariaLabel,
  eager = false,
  role = 'tabpanel',
  className,
  testId,
  children,
}: KeptTabPanelProps) {
  const [mountedOnce, setMountedOnce] = useState<boolean>(() => Boolean(active || eager));
  const panelRef = useRef<HTMLDivElement | null>(null);
  const scrollSnapshotsRef = useRef<Map<HTMLElement, ScrollSnapshot>>(new Map());

  // Synchronously promote to mounted on first activation so there is no blank 1-frame flash.
  if ((active || eager) && !mountedOnce) {
    setMountedOnce(true);
  }

  // Sync `inert` property/attribute and restore recorded scroll positions on activation.
  useLayoutEffect(() => {
    if (!mountedOnce) return;
    const element = panelRef.current;
    if (!element) return;

    syncInertState(element, !active);

    if (active) {
      const snapshots = scrollSnapshotsRef.current;
      for (const [node, pos] of snapshots) {
        if (!node.isConnected) {
          snapshots.delete(node);
          continue;
        }
        node.scrollTop = pos.top;
        node.scrollLeft = pos.left;
      }
    }
  }, [active, mountedOnce]);

  // Clear tracked scroll element references on unmount to avoid retaining detached nodes.
  useEffect(() => {
    const snapshots = scrollSnapshotsRef.current;
    return () => {
      snapshots.clear();
    };
  }, []);

  const handleScrollCapture = useCallback(
    (event: UIEvent<HTMLDivElement>) => {
      if (!active) return;
      const target = event.target;
      if (target instanceof HTMLElement) {
        scrollSnapshotsRef.current.set(target, {
          top: target.scrollTop,
          left: target.scrollLeft,
        });
      }
    },
    [active],
  );

  if (!mountedOnce) {
    return null;
  }

  const content = typeof children === 'function' ? children() : children;

  return (
    <div
      ref={panelRef}
      id={id}
      role={role === 'none' ? undefined : role}
      aria-labelledby={labelledBy}
      aria-label={labelledBy ? undefined : ariaLabel}
      aria-hidden={active ? undefined : 'true'}
      hidden={!active}
      inert={!active}
      data-pane-id={paneId}
      data-pane-state={active ? 'active' : 'inactive'}
      data-testid={testId}
      className={className ? `pane-kept-panel ${className}` : 'pane-kept-panel'}
      onScrollCapture={handleScrollCapture}
    >
      {content}
    </div>
  );
}

export default KeptTabPanel;

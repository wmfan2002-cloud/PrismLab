import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
} from 'react';

export type BoundaryResizeEdge = 'left' | 'right';

export interface UseBoundaryResizeOptions {
  storageKey: string;
  defaultWidth: number;
  min: number;
  max: number;
  step?: number;
  edge: BoundaryResizeEdge;
  disabled?: boolean;
}

export interface BoundaryResizeHandleProps {
  onPointerDown: (event: ReactPointerEvent<HTMLElement>) => void;
  onPointerMove: (event: ReactPointerEvent<HTMLElement>) => void;
  onPointerUp: (event: ReactPointerEvent<HTMLElement>) => void;
  onPointerCancel: (event: ReactPointerEvent<HTMLElement>) => void;
  onLostPointerCapture: (event: ReactPointerEvent<HTMLElement>) => void;
  onDoubleClick: (event: ReactMouseEvent<HTMLElement>) => void;
  onKeyDown: (event: ReactKeyboardEvent<HTMLElement>) => void;
  role: 'separator';
  'aria-orientation': 'vertical';
  'aria-valuenow': number;
  'aria-valuemin': number;
  'aria-valuemax': number;
  tabIndex: number;
}

export interface UseBoundaryResizeResult {
  width: number;
  dragging: boolean;
  handleProps: BoundaryResizeHandleProps;
  reset: () => void;
}

type DragSession = {
  pointerId: number;
  startX: number;
  startWidth: number;
  moved: boolean;
  target: HTMLElement | null;
};

const DRAG_SLOP_PX = 3;

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

function snapStep(value: number, min: number, max: number, step: number): number {
  const clamped = clamp(value, min, max);
  const snapped = min + Math.round((clamped - min) / step) * step;
  if (snapped > max && snapped - step >= min) {
    return snapped - step;
  }
  return clamp(snapped, min, max);
}

function stepAdjacent(current: number, min: number, max: number, step: number, direction: 1 | -1): number {
  const offset = current - min;
  if (offset % step === 0) {
    return snapStep(current + direction * step, min, max, step);
  }
  if (direction > 0) {
    return clamp(min + Math.ceil(offset / step) * step, min, max);
  }
  return clamp(min + Math.floor(offset / step) * step, min, max);
}

function readStoredWidth(
  storageKey: string,
  defaultWidth: number,
  min: number,
  max: number,
  step: number,
): number {
  if (typeof window === 'undefined') return defaultWidth;
  try {
    const raw = window.localStorage.getItem(storageKey);
    if (raw === null || raw.trim() === '') return defaultWidth;
    const parsed = Number(raw);
    if (!Number.isFinite(parsed)) return defaultWidth;
    if (Math.round(parsed) === defaultWidth) return defaultWidth;
    return snapStep(parsed, min, max, step);
  } catch {
    return defaultWidth;
  }
}

function writeStoredWidth(storageKey: string, value: number): void {
  if (typeof window === 'undefined') return;
  try {
    window.localStorage.setItem(storageKey, String(value));
  } catch {
    /* ignore storage errors (private mode / quota exceeded) */
  }
}

function clearStoredWidth(storageKey: string): void {
  if (typeof window === 'undefined') return;
  try {
    window.localStorage.removeItem(storageKey);
  } catch {
    /* ignore storage errors */
  }
}

function setBodyColResizing(active: boolean): void {
  if (typeof document === 'undefined' || !document.body) return;
  if (active) {
    document.body.dataset.resizing = 'col';
  } else if (document.body.dataset.resizing === 'col') {
    delete document.body.dataset.resizing;
  }
}

/**
 * Shared CSP-safe horizontal boundary drag-resize hook.
 * Uses pointer capture + window fallback listeners and returns discrete snapped widths.
 */
export function useBoundaryResize({
  storageKey,
  defaultWidth,
  min,
  max,
  step = 16,
  edge,
  disabled = false,
}: UseBoundaryResizeOptions): UseBoundaryResizeResult {
  const safeMin = Math.min(min, max);
  const safeMax = Math.max(min, max);
  const safeStep = Math.max(1, Math.round(step));
  const safeDefault = clamp(Math.round(defaultWidth), safeMin, safeMax);

  const [width, setWidth] = useState<number>(() =>
    readStoredWidth(storageKey, safeDefault, safeMin, safeMax, safeStep),
  );
  const [dragging, setDragging] = useState(false);

  const widthRef = useRef(width);
  widthRef.current = width;

  const dragRef = useRef<DragSession | null>(null);
  const lastStorageKeyRef = useRef(storageKey);

  const commitWidth = useCallback(
    (next: number) => {
      if (next !== widthRef.current) {
        widthRef.current = next;
        setWidth(next);
      }
      writeStoredWidth(storageKey, next);
    },
    [storageKey],
  );

  const endDrag = useCallback((pointerId?: number) => {
    const drag = dragRef.current;
    if (!drag) return;
    if (pointerId !== undefined && drag.pointerId !== pointerId) return;
    dragRef.current = null;
    setDragging(false);
    setBodyColResizing(false);
    if (drag.target) {
      try {
        if (drag.target.hasPointerCapture?.(drag.pointerId)) {
          drag.target.releasePointerCapture?.(drag.pointerId);
        }
      } catch {
        /* ignore release errors on detached or simulated nodes */
      }
    }
  }, []);

  const reset = useCallback(() => {
    endDrag();
    widthRef.current = safeDefault;
    setWidth(safeDefault);
    clearStoredWidth(storageKey);
  }, [endDrag, safeDefault, storageKey]);

  // Reload stored width when storageKey changes, or clamp if bounds narrow.
  useEffect(() => {
    if (lastStorageKeyRef.current !== storageKey) {
      lastStorageKeyRef.current = storageKey;
      endDrag();
      const loaded = readStoredWidth(storageKey, safeDefault, safeMin, safeMax, safeStep);
      widthRef.current = loaded;
      setWidth(loaded);
      return;
    }
    const clamped =
      widthRef.current === safeDefault
        ? safeDefault
        : snapStep(widthRef.current, safeMin, safeMax, safeStep);
    if (clamped !== widthRef.current) {
      widthRef.current = clamped;
      setWidth(clamped);
    }
  }, [storageKey, safeDefault, safeMin, safeMax, safeStep, endDrag]);

  // Abort any in-flight drag immediately if the resizer becomes disabled.
  useEffect(() => {
    if (disabled) {
      endDrag();
    }
  }, [disabled, endDrag]);

  // Ensure document.body.dataset.resizing is always cleared on unmount.
  useEffect(() => {
    return () => {
      if (dragRef.current) {
        dragRef.current = null;
        setBodyColResizing(false);
      }
    };
  }, []);

  const updateFromClientX = useCallback(
    (clientX: number, pointerId?: number) => {
      const drag = dragRef.current;
      if (!drag) return;
      if (pointerId !== undefined && drag.pointerId !== pointerId) return;
      const deltaX = edge === 'right' ? clientX - drag.startX : drag.startX - clientX;
      if (!drag.moved) {
        if (Math.abs(deltaX) < DRAG_SLOP_PX) return;
        drag.moved = true;
      }
      const next = snapStep(drag.startWidth + deltaX, safeMin, safeMax, safeStep);
      commitWidth(next);
    },
    [commitWidth, edge, safeMin, safeMax, safeStep],
  );

  // Window fallback listeners keep drags responsive outside the thin rail and across blurs.
  useEffect(() => {
    if (!dragging) return;
    const handleWindowPointerMove = (event: PointerEvent) => {
      updateFromClientX(event.clientX, event.pointerId);
    };
    const handleWindowPointerEnd = (event: PointerEvent) => {
      endDrag(event.pointerId);
    };
    const handleWindowBlur = () => {
      endDrag();
    };
    window.addEventListener('pointermove', handleWindowPointerMove);
    window.addEventListener('pointerup', handleWindowPointerEnd);
    window.addEventListener('pointercancel', handleWindowPointerEnd);
    window.addEventListener('blur', handleWindowBlur);
    return () => {
      window.removeEventListener('pointermove', handleWindowPointerMove);
      window.removeEventListener('pointerup', handleWindowPointerEnd);
      window.removeEventListener('pointercancel', handleWindowPointerEnd);
      window.removeEventListener('blur', handleWindowBlur);
    };
  }, [dragging, updateFromClientX, endDrag]);

  const onPointerDown = useCallback(
    (event: ReactPointerEvent<HTMLElement>) => {
      if (disabled || (typeof event.button === 'number' && event.button !== 0)) return;
      event.preventDefault();
      dragRef.current = {
        pointerId: event.pointerId,
        startX: event.clientX,
        startWidth: widthRef.current,
        moved: false,
        target: event.currentTarget,
      };
      setDragging(true);
      setBodyColResizing(true);
      try {
        event.currentTarget.setPointerCapture?.(event.pointerId);
      } catch {
        /* ignore pointer capture errors in synthetic / unsupported environments */
      }
    },
    [disabled],
  );

  const onPointerMove = useCallback(
    (event: ReactPointerEvent<HTMLElement>) => {
      if (disabled) return;
      updateFromClientX(event.clientX, event.pointerId);
    },
    [disabled, updateFromClientX],
  );

  const onPointerUp = useCallback(
    (event: ReactPointerEvent<HTMLElement>) => {
      endDrag(event.pointerId);
    },
    [endDrag],
  );

  const onPointerCancel = useCallback(
    (event: ReactPointerEvent<HTMLElement>) => {
      endDrag(event.pointerId);
    },
    [endDrag],
  );

  const onLostPointerCapture = useCallback(
    (event: ReactPointerEvent<HTMLElement>) => {
      endDrag(event.pointerId);
    },
    [endDrag],
  );

  const onDoubleClick = useCallback(
    (event: ReactMouseEvent<HTMLElement>) => {
      if (disabled) return;
      event.preventDefault();
      reset();
    },
    [disabled, reset],
  );

  const onKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLElement>) => {
      if (disabled || event.nativeEvent.isComposing || event.key === 'Process') return;
      if (event.ctrlKey || event.metaKey || event.altKey) return;
      if (event.key === 'Home') {
        event.preventDefault();
        reset();
        return;
      }
      if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
        event.preventDefault();
        const direction: 1 | -1 =
          event.key === 'ArrowRight'
            ? edge === 'right'
              ? 1
              : -1
            : edge === 'right'
              ? -1
              : 1;
        const next = stepAdjacent(widthRef.current, safeMin, safeMax, safeStep, direction);
        commitWidth(next);
      }
    },
    [disabled, edge, safeMin, safeMax, safeStep, reset, commitWidth],
  );

  return {
    width,
    dragging,
    handleProps: {
      onPointerDown,
      onPointerMove,
      onPointerUp,
      onPointerCancel,
      onLostPointerCapture,
      onDoubleClick,
      onKeyDown,
      role: 'separator',
      'aria-orientation': 'vertical',
      'aria-valuenow': width,
      'aria-valuemin': safeMin,
      'aria-valuemax': safeMax,
      tabIndex: 0,
    },
    reset,
  };
}

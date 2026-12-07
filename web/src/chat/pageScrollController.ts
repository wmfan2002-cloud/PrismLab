import { motionReduced } from '../shell/motion';

export type PageScrollKey = 'PageUp' | 'PageDown';

export const CONVERSATION_PAGE_SCROLL_EVENT = 'prismlab:viewport-page-scroll';
export type ConversationPageScrollDetail = {
  key: PageScrollKey;
  phase: 'start' | 'boundary';
};

const PAGE_SCROLL_ANIMATION_MS = 150;
const PAGE_SCROLL_ACCELERATION_MS = 400;
const PAGE_SCROLL_MAX_MULTIPLIER = 2;
const PAGE_SCROLL_ALIGNMENT_OFFSET_PX = 36;
const PAGE_SCROLL_BOUNDARY_EPSILON_PX = 1;
const PAGE_SCROLL_HOLD_DELAY_MS = PAGE_SCROLL_ANIMATION_MS;

type ScrollMetrics = {
  clientHeight: number;
  scrollHeight: number;
  scrollTop: number;
};

type PageScrollKeyEvent = {
  altKey: boolean;
  ctrlKey: boolean;
  defaultPrevented: boolean;
  isComposing: boolean;
  key: string;
  keyCode: number;
  metaKey: boolean;
  shiftKey: boolean;
};

function canScrollInDirection({ clientHeight, scrollHeight, scrollTop }: ScrollMetrics, key: PageScrollKey): boolean {
  const maxScrollTop = Math.max(0, scrollHeight - clientHeight);
  const clampedScrollTop = Math.min(maxScrollTop, Math.max(0, scrollTop));
  return key === 'PageUp'
    ? clampedScrollTop > PAGE_SCROLL_BOUNDARY_EPSILON_PX
    : clampedScrollTop < maxScrollTop - PAGE_SCROLL_BOUNDARY_EPSILON_PX;
}

/**
 * Forwards unmodified `PageUp` / `PageDown` from the composer textarea to the conversation viewport
 * only when the textarea itself cannot scroll further in that direction and IME is not composing.
 */
export function getTimelinePageScrollKey(
  event: PageScrollKeyEvent,
  textarea: ScrollMetrics,
): PageScrollKey | null {
  if (event.key !== 'PageUp' && event.key !== 'PageDown') return null;
  if (
    event.defaultPrevented ||
    event.isComposing ||
    event.keyCode === 229 ||
    event.altKey ||
    event.ctrlKey ||
    event.metaKey ||
    event.shiftKey
  ) {
    return null;
  }
  return canScrollInDirection(textarea, event.key) ? null : event.key;
}

function getDirection(key: PageScrollKey): -1 | 1 {
  return key === 'PageUp' ? -1 : 1;
}

function getPageScrollDistance(viewport: HTMLElement): number {
  const height = viewport.getBoundingClientRect().height || viewport.clientHeight;
  return Math.max(48, height - PAGE_SCROLL_ALIGNMENT_OFFSET_PX);
}

function getPageScrollMultiplier(holdElapsedMs: number): number {
  const progress = Math.max(0, holdElapsedMs) / PAGE_SCROLL_ACCELERATION_MS;
  return 1 + Math.min(progress, 1) * (PAGE_SCROLL_MAX_MULTIPLIER - 1);
}

function easeInOut(progress: number): number {
  const ax = 3 * 0.42 - 3 * 0.58 + 1;
  const bx = 3 * (0.58 - 2 * 0.42);
  const cx = 3 * 0.42;
  const ay = -2;
  const by = 3;
  const x = (value: number) => ((ax * value + bx) * value + cx) * value;
  const y = (value: number) => (ay * value + by) * value * value;
  let value = progress;
  for (let index = 0; index < 5; index += 1) {
    const delta = x(value) - progress;
    const derivative = (3 * ax * value + 2 * bx) * value + cx;
    if (Math.abs(delta) < 1e-4 || derivative === 0) break;
    value = Math.min(1, Math.max(0, value - delta / derivative));
  }
  return y(value);
}

export function createPageScrollController({
  getViewport,
  isReducedMotion = motionReduced,
  onScrollStart,
  onScrollBoundary,
}: {
  getViewport: () => HTMLElement | null;
  isReducedMotion?: () => boolean;
  onScrollStart?: (key: PageScrollKey) => void;
  onScrollBoundary?: (key: PageScrollKey) => void;
}) {
  const state = {
    activeKey: null as PageScrollKey | null,
    discreteFrame: 0,
    holdDelayTimer: 0,
    holdFrame: 0,
    holdStartTime: 0,
    lastFrameTime: 0,
    holdActive: false,
  };

  const cancelDiscrete = () => {
    if (state.discreteFrame !== 0) {
      window.cancelAnimationFrame(state.discreteFrame);
      state.discreteFrame = 0;
    }
  };

  const stop = (cancelDiscreteAnimation: boolean) => {
    if (state.holdDelayTimer !== 0) {
      window.clearTimeout(state.holdDelayTimer);
      state.holdDelayTimer = 0;
    }
    if (state.holdFrame !== 0) {
      window.cancelAnimationFrame(state.holdFrame);
      state.holdFrame = 0;
    }
    if (cancelDiscreteAnimation) cancelDiscrete();
    state.activeKey = null;
    state.holdStartTime = 0;
    state.lastFrameTime = 0;
    state.holdActive = false;
  };

  const scrollByStep = (viewport: HTMLElement, key: PageScrollKey, deltaY: number) => {
    cancelDiscrete();
    if (isReducedMotion()) {
      viewport.scrollTop += deltaY;
      if (!canScrollInDirection(viewport, key)) onScrollBoundary?.(key);
      return;
    }
    const startScrollTop = viewport.scrollTop;
    const startTime = performance.now();
    const step = (now: number) => {
      const progress = Math.min(1, (now - startTime) / PAGE_SCROLL_ANIMATION_MS);
      viewport.scrollTop = startScrollTop + deltaY * easeInOut(progress);
      if (progress < 1) {
        state.discreteFrame = window.requestAnimationFrame(step);
        return;
      }
      state.discreteFrame = 0;
      if (!canScrollInDirection(viewport, key)) onScrollBoundary?.(key);
    };
    state.discreteFrame = window.requestAnimationFrame(step);
  };

  const startHold = (key: PageScrollKey, viewport: HTMLElement) => {
    cancelDiscrete();
    state.holdActive = true;
    state.holdStartTime = performance.now();
    state.lastFrameTime = state.holdStartTime;

    const step = (now: number) => {
      if (state.activeKey !== key) {
        state.holdFrame = 0;
        return;
      }
      const deltaMs = Math.max(0, now - state.lastFrameTime);
      state.lastFrameTime = now;
      const distance = getPageScrollDistance(viewport);
      const velocity = (distance * getPageScrollMultiplier(now - state.holdStartTime)) / PAGE_SCROLL_ANIMATION_MS;
      const previous = viewport.scrollTop;
      viewport.scrollTop = previous + velocity * deltaMs * getDirection(key);
      if (deltaMs > 0 && viewport.scrollTop === previous) {
        onScrollBoundary?.(key);
        stop(true);
        return;
      }
      state.holdFrame = window.requestAnimationFrame(step);
    };
    state.holdFrame = window.requestAnimationFrame(step);
  };

  return {
    handleKeyDown(key: PageScrollKey) {
      const viewport = getViewport();
      if (!viewport) return;
      if (!canScrollInDirection(viewport, key)) {
        onScrollBoundary?.(key);
        return;
      }
      if (state.activeKey === key) return;
      stop(true);
      state.activeKey = key;
      onScrollStart?.(key);
      scrollByStep(viewport, key, getPageScrollDistance(viewport) * getDirection(key));
      state.holdDelayTimer = window.setTimeout(() => {
        state.holdDelayTimer = 0;
        if (state.activeKey !== key) return;
        startHold(key, viewport);
      }, PAGE_SCROLL_HOLD_DELAY_MS);
    },
    handleKeyUp(key: string) {
      if (state.activeKey !== key) return;
      stop(state.holdActive);
    },
    releaseActiveKey() {
      stop(state.holdActive);
    },
    dispose() {
      stop(true);
    },
  };
}

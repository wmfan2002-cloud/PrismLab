import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type RefObject } from 'react';
import { motionReduced } from '../shell/motion';

const NARROW_VIEWPORT_QUERY = '(max-width: 760px)';
const MIN_CONTAINER_WIDTH = 460;
const USER_PROMPT_SELECTOR = '.chat-message.user, [data-role="user"]';
const SKIP_USER_TEXT_SELECTOR = '.message-footer, .message-actions, .message-meta-pills, .sr-only, button, script, style';
const SKIP_REPLY_TEXT_SELECTOR = '.message-footer, .message-actions, .turn-details, .turn-process, .turn-header, .turn-status, .turn-changed-files, .sr-only, button, script, style';
const THROTTLE_IDLE_MS = 180;
const THROTTLE_RUNNING_MS = 800;
const FLASH_DURATION_MS = 950;
const MAX_DOT_SLOTS = 28;
const MIN_DOT_SLOTS = 8;
const SLOT_PITCH_PX = 13;
const RAIL_VERTICAL_MARGIN_PX = 96;
const JUMP_TOP_OFFSET_PX = 24;

export type PromptTurnStatus = 'running' | 'failed' | 'interrupted' | 'attention' | 'completed' | 'idle';

export type TimelineMinimapProps = {
  scrollContainerRef: RefObject<HTMLElement | null>;
  running?: boolean;
  scopeKey?: string | null;
  visible?: boolean;
  onScrubStart?: () => void;
  onNavigate?: (target: HTMLElement | null, targetScrollTop: number) => void;
};

type PromptEntry = {
  id: string;
  messageId: string | null;
  anchorKey: string | null;
  index: number;
  element: HTMLElement;
  userText: string;
  replyText: string;
  status: PromptTurnStatus;
};

type PromptSlot = {
  id: string;
  from: number;
  to: number;
  primary: PromptEntry;
  userText: string;
  replyText: string;
  status: PromptTurnStatus;
  promptIds: string[];
};

const STATUS_PRIORITY: Record<PromptTurnStatus, number> = {
  running: 5,
  failed: 4,
  interrupted: 3,
  attention: 2,
  completed: 1,
  idle: 0,
};

const STATUS_LABEL: Partial<Record<PromptTurnStatus, string>> = {
  running: '运行中',
  failed: '失败',
  interrupted: '已中断',
  attention: '待核对',
};

function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, value));
}

function isHiddenNode(node: HTMLElement): boolean {
  if (node.closest('[hidden], [inert]')) return true;
  const closedDetails = node.closest('details:not([open])');
  if (closedDetails && !node.closest('summary')) return true;
  return false;
}

function extractCleanText(root: HTMLElement, skipSelector: string, maxChars: number): string {
  if (typeof document === 'undefined' || typeof document.createTreeWalker !== 'function') {
    const fallback = (root.textContent ?? '').replace(/\s+/g, ' ').trim();
    return fallback.length <= maxChars ? fallback : `${fallback.slice(0, maxChars - 1)}…`;
  }
  let collected = '';
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  let current = walker.nextNode();
  while (current && collected.length < maxChars + 24) {
    const parent = current.parentElement;
    if (!parent || !parent.closest(skipSelector)) {
      const piece = (current.nodeValue ?? '').replace(/\s+/g, ' ').trim();
      if (piece) {
        collected = collected ? `${collected} ${piece}` : piece;
      }
    }
    current = walker.nextNode();
  }
  if (collected.length <= maxChars) return collected;
  return `${collected.slice(0, maxChars - 1)}…`;
}

function extractUserExcerpt(node: HTMLElement): string {
  const target = node.querySelector<HTMLElement>('.message-content') ?? node;
  return extractCleanText(target, SKIP_USER_TEXT_SELECTOR, 180);
}

function turnStatusFromNode(node: HTMLElement): PromptTurnStatus {
  if (node.classList.contains('state-running')) return 'running';
  if (node.classList.contains('state-failed') || node.querySelector('.turn-error') !== null) return 'failed';
  if (node.classList.contains('state-interrupted')) return 'interrupted';
  if (node.classList.contains('state-reconcile')) return 'attention';
  if (node.classList.contains('state-completed')) return 'completed';
  return 'idle';
}

function pickHigherStatus(left: PromptTurnStatus, right: PromptTurnStatus): PromptTurnStatus {
  return STATUS_PRIORITY[right] > STATUS_PRIORITY[left] ? right : left;
}

function extractFollowingAssistantPreview(userNode: HTMLElement, container: HTMLElement): { replyText: string; status: PromptTurnStatus } {
  const transcriptRoot = userNode.closest<HTMLElement>('.transcript');
  let wrapper: HTMLElement = userNode;
  if (transcriptRoot) {
    while (wrapper.parentElement && wrapper.parentElement !== transcriptRoot) {
      wrapper = wrapper.parentElement;
    }
  } else {
    while (wrapper.parentElement && wrapper.parentElement !== container && wrapper.parentElement.classList.contains('transcript-entry')) {
      wrapper = wrapper.parentElement;
    }
  }

  let replyText = '';
  let status: PromptTurnStatus = 'idle';
  let sibling = wrapper.nextElementSibling;
  while (sibling instanceof HTMLElement) {
    if (isHiddenNode(sibling)) {
      sibling = sibling.nextElementSibling;
      continue;
    }
    if (sibling.matches(USER_PROMPT_SELECTOR) || sibling.querySelector(USER_PROMPT_SELECTOR) !== null) {
      break;
    }

    if (sibling.classList.contains('transcript-turn')) {
      status = pickHigherStatus(status, turnStatusFromNode(sibling));
      const bodies = sibling.querySelectorAll<HTMLElement>('.assistant-message-body');
      for (let idx = bodies.length - 1; idx >= 0; idx -= 1) {
        const body = bodies[idx];
        if (isHiddenNode(body) || body.closest('.turn-process')) continue;
        const text = extractCleanText(body, SKIP_REPLY_TEXT_SELECTOR, 200);
        if (text) {
          replyText = text;
          break;
        }
      }
      if (!replyText) {
        const errorText = sibling.querySelector<HTMLElement>('.turn-error-title')?.textContent?.replace(/\s+/g, ' ').trim();
        if (errorText) replyText = errorText.length <= 200 ? errorText : `${errorText.slice(0, 199)}…`;
      }
    } else if (
      sibling.classList.contains('chat-message')
      && !sibling.classList.contains('user')
      && !sibling.classList.contains('system')
    ) {
      const content = sibling.querySelector<HTMLElement>('.message-content') ?? sibling;
      const text = extractCleanText(content, SKIP_REPLY_TEXT_SELECTOR, 200);
      if (text) replyText = text;
    } else {
      const nestedTurn = sibling.querySelector<HTMLElement>('.transcript-turn');
      if (nestedTurn && !isHiddenNode(nestedTurn)) {
        status = pickHigherStatus(status, turnStatusFromNode(nestedTurn));
        const body = nestedTurn.querySelector<HTMLElement>('.assistant-message-body');
        if (body && !isHiddenNode(body)) {
          const text = extractCleanText(body, SKIP_REPLY_TEXT_SELECTOR, 200);
          if (text) replyText = text;
        }
      }
    }

    sibling = sibling.nextElementSibling;
  }

  return { replyText, status };
}

function collectUserPrompts(container: HTMLElement, previous: readonly PromptEntry[] = []): PromptEntry[] {
  const raw = [...container.querySelectorAll<HTMLElement>(USER_PROMPT_SELECTOR)].filter(
    node => !isHiddenNode(node) && !node.parentElement?.closest(USER_PROMPT_SELECTOR),
  );
  if (raw.length === 0) return [];

  const prevByElement = new Map<HTMLElement, PromptEntry>();
  for (const item of previous) {
    prevByElement.set(item.element, item);
  }

  let allSame = raw.length === previous.length;
  const next: PromptEntry[] = raw.map((element, idx) => {
    const messageId = element.dataset.messageId?.trim() || null;
    const anchorKey =
      element.dataset.transcriptAnchor?.trim()
      || element.querySelector<HTMLElement>('[data-transcript-anchor]')?.dataset.transcriptAnchor?.trim()
      || null;
    const id = messageId ?? anchorKey ?? `prompt-${idx + 1}`;
    const prev = prevByElement.get(element);
    const sameIdentity = prev !== undefined && prev.id === id;
    const userText = sameIdentity && prev.userText ? prev.userText : extractUserExcerpt(element);
    const canReusePreview =
      sameIdentity
      && idx < raw.length - 1
      && prev.status === 'completed'
      && prev.replyText.length > 0;
    const { replyText, status } = canReusePreview
      ? { replyText: prev.replyText, status: prev.status }
      : extractFollowingAssistantPreview(element, container);
    if (
      sameIdentity
      && prev.index === idx + 1
      && prev.userText === userText
      && prev.replyText === replyText
      && prev.status === status
    ) {
      if (previous[idx] !== prev) allSame = false;
      return prev;
    }
    allSame = false;
    return {
      id,
      messageId,
      anchorKey,
      index: idx + 1,
      element,
      userText,
      replyText,
      status,
    };
  });
  return allSame ? (previous as PromptEntry[]) : next;
}

function samePrompts(left: readonly PromptEntry[], right: readonly PromptEntry[]): boolean {
  if (left.length !== right.length) return false;
  for (let i = 0; i < left.length; i += 1) {
    const a = left[i];
    const b = right[i];
    if (
      a.id !== b.id
      || a.index !== b.index
      || a.element !== b.element
      || a.userText !== b.userText
      || a.replyText !== b.replyText
      || a.status !== b.status
    ) {
      return false;
    }
  }
  return true;
}

function bucketPrompts(prompts: readonly PromptEntry[], capacity: number): PromptSlot[] {
  if (prompts.length === 0) return [];
  const limit = Math.max(MIN_DOT_SLOTS, Math.min(MAX_DOT_SLOTS, capacity));
  if (prompts.length <= limit) {
    return prompts.map(prompt => ({
      id: prompt.id,
      from: prompt.index,
      to: prompt.index,
      primary: prompt,
      userText: prompt.userText,
      replyText: prompt.replyText,
      status: prompt.status,
      promptIds: [prompt.id],
    }));
  }

  const slots: PromptSlot[] = [];
  for (let slotIndex = 0; slotIndex < limit; slotIndex += 1) {
    const start = Math.floor((slotIndex * prompts.length) / limit);
    const end = Math.max(start + 1, Math.floor(((slotIndex + 1) * prompts.length) / limit));
    const slice = prompts.slice(start, end);
    if (slice.length === 0) continue;
    const primary = slice[0];
    const tail = slice[slice.length - 1];
    let mergedStatus: PromptTurnStatus = 'idle';
    for (const item of slice) {
      mergedStatus = pickHigherStatus(mergedStatus, item.status);
    }
    slots.push({
      id: `${primary.id}:${tail.id}`,
      from: primary.index,
      to: tail.index,
      primary,
      userText: primary.userText,
      replyText: primary.replyText,
      status: mergedStatus,
      promptIds: slice.map(item => item.id),
    });
  }
  return slots;
}

function resolveConnectedElement(container: HTMLElement, entry: PromptEntry): HTMLElement | null {
  if (entry.element.isConnected && container.contains(entry.element)) return entry.element;
  if (entry.messageId) {
    for (const node of container.querySelectorAll<HTMLElement>('[data-message-id]')) {
      if (node.dataset.messageId === entry.messageId) return node;
    }
  }
  if (entry.anchorKey) {
    for (const node of container.querySelectorAll<HTMLElement>('[data-transcript-anchor]')) {
      if (node.dataset.transcriptAnchor === entry.anchorKey) {
        return node.closest<HTMLElement>(USER_PROMPT_SELECTOR) ?? node;
      }
    }
  }
  return null;
}

type PromptOffset = { id: string; top: number };
type PromptOffsetCache = { scrollHeight: number; entries: PromptOffset[] };

function measurePromptOffsets(container: HTMLElement, prompts: readonly PromptEntry[]): PromptOffsetCache {
  const scrollHeight = container.scrollHeight;
  if (prompts.length === 0) return { scrollHeight, entries: [] };
  const containerRect = container.getBoundingClientRect();
  const scrollTop = container.scrollTop;
  const entries: PromptOffset[] = [];
  for (const prompt of prompts) {
    const el = resolveConnectedElement(container, prompt);
    if (!el) continue;
    const rect = el.getBoundingClientRect();
    entries.push({ id: prompt.id, top: scrollTop + rect.top - containerRect.top });
  }
  return { scrollHeight, entries };
}

function resolveActiveFromCachedOffsets(
  container: HTMLElement,
  prompts: readonly PromptEntry[],
  cache: PromptOffsetCache,
): { activeId: string | null; nextCache: PromptOffsetCache } {
  if (prompts.length === 0) return { activeId: null, nextCache: cache };
  const scrollHeight = container.scrollHeight;
  const scrollTop = container.scrollTop;
  const clientHeight = container.clientHeight;
  const distFromBottom = scrollHeight - scrollTop - clientHeight;
  if (scrollHeight > clientHeight + 8 && distFromBottom <= 24) {
    return { activeId: prompts[prompts.length - 1].id, nextCache: cache };
  }

  let effectiveCache = cache;
  if (
    effectiveCache.scrollHeight !== scrollHeight
    || effectiveCache.entries.length !== prompts.length
  ) {
    effectiveCache = measurePromptOffsets(container, prompts);
  }
  const offsets = effectiveCache.entries;
  if (offsets.length === 0) return { activeId: prompts[0].id, nextCache: effectiveCache };

  const readingLineTop = scrollTop + clamp(clientHeight * 0.28, 36, 120);
  // Binary search over cached content-relative offsets — O(log N) with zero layout reads during scroll.
  let low = 0;
  let high = offsets.length - 1;
  let chosenIndex = 0;
  while (low <= high) {
    const mid = (low + high) >> 1;
    if (offsets[mid].top <= readingLineTop) {
      chosenIndex = mid;
      low = mid + 1;
    } else {
      high = mid - 1;
    }
  }
  return { activeId: offsets[chosenIndex].id, nextCache: effectiveCache };
}

export default function TimelineMinimap({
  scrollContainerRef,
  running = false,
  scopeKey,
  visible = true,
  onScrubStart,
  onNavigate,
}: TimelineMinimapProps) {
  const runningRef = useRef(running);
  runningRef.current = running;

  const [narrowViewport, setNarrowViewport] = useState<boolean>(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return false;
    return window.matchMedia(NARROW_VIEWPORT_QUERY).matches;
  });

  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return;
    const media = window.matchMedia(NARROW_VIEWPORT_QUERY);
    setNarrowViewport(media.matches);
    const onChange = (event: MediaQueryListEvent) => setNarrowViewport(event.matches);
    media.addEventListener('change', onChange);
    return () => media.removeEventListener('change', onChange);
  }, []);

  const [prompts, setPrompts] = useState<PromptEntry[]>([]);
  const promptsRef = useRef(prompts);
  promptsRef.current = prompts;

  const [activePromptId, setActivePromptId] = useState<string | null>(null);
  const [containerHeight, setContainerHeight] = useState(0);
  const [containerTooNarrow, setContainerTooNarrow] = useState(false);
  const [statusMessage, setStatusMessage] = useState('');

  const navRef = useRef<HTMLElement>(null);
  const flashedRef = useRef<{ element: HTMLElement; timer: number } | null>(null);
  const lastScrollMetricsRef = useRef<{ scrollTop: number; scrollHeight: number; clientHeight: number } | null>(null);
  const offsetCacheRef = useRef<PromptOffsetCache>({ scrollHeight: -1, entries: [] });
  const visiblePromptIdsRef = useRef<Set<string>>(new Set());

  const clearFlash = useCallback(() => {
    const active = flashedRef.current;
    if (!active) return;
    window.clearTimeout(active.timer);
    active.element.classList.remove('message-jump-flash');
    flashedRef.current = null;
  }, []);

  useEffect(() => clearFlash, [clearFlash]);

  const flashElement = useCallback(
    (element: HTMLElement) => {
      clearFlash();
      element.classList.remove('message-jump-flash');
      void element.offsetWidth;
      element.classList.add('message-jump-flash');
      const timer = window.setTimeout(() => {
        element.classList.remove('message-jump-flash');
        if (flashedRef.current?.element === element) {
          flashedRef.current = null;
        }
      }, FLASH_DURATION_MS);
      flashedRef.current = { element, timer };
    },
    [clearFlash],
  );

  // Reset state cleanly when switching conversations.
  useEffect(() => {
    lastScrollMetricsRef.current = null;
    offsetCacheRef.current = { scrollHeight: -1, entries: [] };
    visiblePromptIdsRef.current.clear();
    setActivePromptId(null);
    setStatusMessage('');
  }, [scopeKey]);

  const refreshPrompts = useCallback(() => {
    const container = scrollContainerRef.current;
    if (!container || !visible || narrowViewport) return;

    const width = container.clientWidth;
    const height = container.clientHeight;
    const tooNarrow = width > 0 && width < MIN_CONTAINER_WIDTH;
    setContainerTooNarrow(current => (current === tooNarrow ? current : tooNarrow));
    setContainerHeight(current => (Math.abs(current - height) >= 8 ? height : current));
    if (tooNarrow) return;

    const next = collectUserPrompts(container, promptsRef.current);
    const promptsUnchanged = next === promptsRef.current || samePrompts(promptsRef.current, next);
    if (!promptsUnchanged) {
      promptsRef.current = next;
      offsetCacheRef.current = { scrollHeight: -1, entries: [] };
      setPrompts(next);
    }
    if (next.length < 1) {
      lastScrollMetricsRef.current = null;
      offsetCacheRef.current = { scrollHeight: -1, entries: [] };
      setActivePromptId(current => (current === null ? current : null));
      return;
    }

    const scrollTop = container.scrollTop;
    const scrollHeight = container.scrollHeight;
    const prevMetrics = lastScrollMetricsRef.current;
    const scrollUnchanged = prevMetrics !== null
      && prevMetrics.scrollTop === scrollTop
      && prevMetrics.scrollHeight === scrollHeight
      && prevMetrics.clientHeight === height;
    if (promptsUnchanged && scrollUnchanged) return;

    lastScrollMetricsRef.current = { scrollTop, scrollHeight, clientHeight: height };
    if (!promptsUnchanged || offsetCacheRef.current.scrollHeight !== scrollHeight) {
      offsetCacheRef.current = measurePromptOffsets(container, next);
    }
    const resolved = resolveActiveFromCachedOffsets(container, next, offsetCacheRef.current);
    offsetCacheRef.current = resolved.nextCache;
    setActivePromptId(current => (current === resolved.activeId ? current : resolved.activeId));
  }, [scrollContainerRef, visible, narrowViewport]);

  // Keep IntersectionObserver attached to current prompt elements so visibility changes update without layout reads.
  useEffect(() => {
    if (!visible || narrowViewport || containerTooNarrow || prompts.length < 1) return;
    if (typeof IntersectionObserver === 'undefined') return;
    const container = scrollContainerRef.current;
    if (!container) return;

    const elementToId = new Map<Element, string>();
    for (const prompt of prompts) {
      if (prompt.element.isConnected) elementToId.set(prompt.element, prompt.id);
    }
    if (elementToId.size === 0) return;

    const visibleSet = visiblePromptIdsRef.current;
    visibleSet.clear();

    const observer = new IntersectionObserver(
      entries => {
        for (const entry of entries) {
          const id = elementToId.get(entry.target);
          if (!id) continue;
          if (entry.isIntersecting) visibleSet.add(id);
          else visibleSet.delete(id);
        }
      },
      { root: container, rootMargin: '0px 0px -65% 0px', threshold: 0 },
    );
    for (const el of elementToId.keys()) observer.observe(el);
    return () => {
      observer.disconnect();
      visibleSet.clear();
    };
  }, [prompts, visible, narrowViewport, containerTooNarrow, scrollContainerRef]);

  // Refresh once immediately after streaming settles so final reply preview & turn status stay accurate
  // without observing characterData or attribute mutations on every streamed token.
  const prevRunningRef = useRef(running);
  useEffect(() => {
    const wasRunning = prevRunningRef.current;
    prevRunningRef.current = running;
    if (wasRunning && !running && visible && !narrowViewport) {
      refreshPrompts();
    }
  }, [running, visible, narrowViewport, refreshPrompts]);

  // Observe DOM updates, container resizes, and rAF-throttled scrolling.
  useEffect(() => {
    if (!visible || narrowViewport) return;
    const container = scrollContainerRef.current;
    if (!container) return;

    let domTimer: number | undefined;
    let lastMeasuredAt = 0;
    let scrollRaf: number | null = null;

    const runMeasure = () => {
      domTimer = undefined;
      if (typeof document !== 'undefined' && document.visibilityState === 'hidden') return;
      lastMeasuredAt = Date.now();
      refreshPrompts();
    };

    const scheduleMeasure = () => {
      const interval = runningRef.current ? THROTTLE_RUNNING_MS : THROTTLE_IDLE_MS;
      const elapsed = Date.now() - lastMeasuredAt;
      if (elapsed >= interval) {
        if (domTimer !== undefined) {
          window.clearTimeout(domTimer);
          domTimer = undefined;
        }
        runMeasure();
      } else if (domTimer === undefined) {
        domTimer = window.setTimeout(runMeasure, interval - elapsed);
      }
    };

    const onScroll = () => {
      if (scrollRaf !== null) return;
      scrollRaf = window.requestAnimationFrame(() => {
        scrollRaf = null;
        const currentPrompts = promptsRef.current;
        if (currentPrompts.length < 1) return;
        const width = container.clientWidth;
        if (width > 0 && width < MIN_CONTAINER_WIDTH) return;
        const scrollTop = container.scrollTop;
        const scrollHeight = container.scrollHeight;
        const clientHeight = container.clientHeight;
        const prevMetrics = lastScrollMetricsRef.current;
        if (
          prevMetrics !== null
          && prevMetrics.scrollTop === scrollTop
          && prevMetrics.scrollHeight === scrollHeight
          && prevMetrics.clientHeight === clientHeight
        ) {
          return;
        }
        lastScrollMetricsRef.current = { scrollTop, scrollHeight, clientHeight };
        const resolved = resolveActiveFromCachedOffsets(container, currentPrompts, offsetCacheRef.current);
        offsetCacheRef.current = resolved.nextCache;
        setActivePromptId(current => (current === resolved.activeId ? current : resolved.activeId));
      });
    };

    runMeasure();

    const resizeObserver = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(scheduleMeasure);
    resizeObserver?.observe(container);
    if (container.firstElementChild) {
      resizeObserver?.observe(container.firstElementChild);
    }

    const mutationObserver = typeof MutationObserver === 'undefined' ? null : new MutationObserver(scheduleMeasure);
    mutationObserver?.observe(container, {
      childList: true,
      subtree: true,
    });

    container.addEventListener('scroll', onScroll, { passive: true });

    return () => {
      if (domTimer !== undefined) window.clearTimeout(domTimer);
      if (scrollRaf !== null) window.cancelAnimationFrame(scrollRaf);
      resizeObserver?.disconnect();
      mutationObserver?.disconnect();
      container.removeEventListener('scroll', onScroll);
    };
  }, [scrollContainerRef, visible, narrowViewport, refreshPrompts]);

  const capacity = useMemo(() => {
    if (containerHeight <= 0) return MAX_DOT_SLOTS;
    return clamp(Math.floor((containerHeight - RAIL_VERTICAL_MARGIN_PX) / SLOT_PITCH_PX), MIN_DOT_SLOTS, MAX_DOT_SLOTS);
  }, [containerHeight]);

  const slots = useMemo(() => bucketPrompts(prompts, capacity), [prompts, capacity]);

  const shouldRender = visible && !narrowViewport && !containerTooNarrow && prompts.length >= 1 && slots.length >= 1;

  // Forward wheel scrolling over the left dot rail to the conversation container.
  useEffect(() => {
    const nav = navRef.current;
    if (!shouldRender || !nav) return;
    const onWheel = (event: WheelEvent) => {
      const container = scrollContainerRef.current;
      if (!container) return;
      if (event.deltaY === 0 && event.deltaX === 0) return;
      event.preventDefault();
      if (event.deltaY < 0) onScrubStart?.();
      const multiplier = event.deltaMode === 1 ? 24 : event.deltaMode === 2 ? container.clientHeight : 1;
      container.scrollTop += event.deltaY * multiplier;
      if (event.deltaX !== 0) container.scrollLeft += event.deltaX * multiplier;
    };
    nav.addEventListener('wheel', onWheel, { passive: false });
    return () => nav.removeEventListener('wheel', onWheel);
  }, [shouldRender, scrollContainerRef, onScrubStart]);

  const jumpToSlot = useCallback(
    (slot: PromptSlot) => {
      const container = scrollContainerRef.current;
      if (!container) return;
      const target = resolveConnectedElement(container, slot.primary);
      if (!target) return;

      const containerRect = container.getBoundingClientRect();
      const targetRect = target.getBoundingClientRect();
      const maxScroll = Math.max(0, container.scrollHeight - container.clientHeight);
      const targetTop = clamp(
        container.scrollTop + targetRect.top - containerRect.top - JUMP_TOP_OFFSET_PX,
        0,
        maxScroll,
      );

      onNavigate?.(target, targetTop);
      lastScrollMetricsRef.current = null;
      setActivePromptId(slot.primary.id);

      const reduced = motionReduced();
      if (typeof container.scrollTo === 'function') {
        container.scrollTo({ top: targetTop, behavior: reduced ? 'auto' : 'smooth' });
      } else {
        container.scrollTop = targetTop;
      }

      flashElement(target);
      const rangeLabel = slot.from === slot.to ? `第 ${slot.from} 条` : `第 ${slot.from}–${slot.to} 条`;
      setStatusMessage(`已跳转到${rangeLabel}消息`);
    },
    [scrollContainerRef, onNavigate, flashElement],
  );

  const handleDotKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLButtonElement>, index: number) => {
      if (!['ArrowUp', 'ArrowDown', 'Home', 'End'].includes(event.key)) return;
      const buttons = navRef.current?.querySelectorAll<HTMLButtonElement>('.prompt-dot-item');
      if (!buttons || buttons.length === 0) return;
      event.preventDefault();
      let nextIndex = index;
      if (event.key === 'ArrowUp') nextIndex = Math.max(0, index - 1);
      else if (event.key === 'ArrowDown') nextIndex = Math.min(buttons.length - 1, index + 1);
      else if (event.key === 'Home') nextIndex = 0;
      else if (event.key === 'End') nextIndex = buttons.length - 1;
      buttons[nextIndex]?.focus();
    },
    [],
  );

  if (!shouldRender) return null;

  return (
    <nav ref={navRef} className="prompt-dot-nav" aria-label="对话消息导航">
      {slots.map((slot, slotIndex) => {
        const isActive = activePromptId !== null && slot.promptIds.includes(activePromptId);
        const statusText = STATUS_LABEL[slot.status];
        const indexBadge = slot.from === slot.to ? `#${slot.from}` : `#${slot.from}–${slot.to}`;
        const ariaSummary = slot.userText ? `：${slot.userText.slice(0, 60)}` : '';
        const ariaLabel = slot.from === slot.to
          ? `跳转到第 ${slot.from} 条提问${ariaSummary}`
          : `跳转到第 ${slot.from} 至 ${slot.to} 条提问${ariaSummary}`;

        return (
          <button
            key={slot.id}
            type="button"
            className="prompt-dot-item"
            data-active={isActive ? 'true' : undefined}
            data-status={slot.status !== 'idle' && slot.status !== 'completed' ? slot.status : undefined}
            aria-label={ariaLabel}
            aria-current={isActive ? 'location' : undefined}
            onClick={() => jumpToSlot(slot)}
            onKeyDown={event => handleDotKeyDown(event, slotIndex)}
          >
            <span className="prompt-dot-pill" aria-hidden="true"/>
            <span className="prompt-dot-preview" aria-hidden="true">
              <span className="prompt-dot-preview-head">
                <span className="prompt-dot-preview-badge">{indexBadge}</span>
                {statusText && (
                  <span className="prompt-dot-preview-status" data-status={slot.status}>
                    <span className="prompt-dot-preview-status-dot"/>
                    <span>{statusText}</span>
                  </span>
                )}
              </span>
              <span className="prompt-dot-preview-prompt">{slot.userText || '（空白消息）'}</span>
              {slot.replyText && (
                <span className="prompt-dot-preview-reply">{slot.replyText}</span>
              )}
            </span>
          </button>
        );
      })}
      <span className="sr-only" role="status">{statusMessage}</span>
    </nav>
  );
}

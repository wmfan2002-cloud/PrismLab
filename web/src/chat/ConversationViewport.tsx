import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from 'react';
import { ArrowDown, ArrowUp } from 'lucide-react';
import { Button, Notice } from '../ui';
import { Hint } from '../ui/Hint';
import { motionReduced } from '../shell/motion';
import ConversationFind from './ConversationFind';
import { readScrollMemory, writeScrollMemory } from './conversationScrollMemory';
import { CONVERSATION_PAGE_SCROLL_EVENT, type ConversationPageScrollDetail } from './pageScrollController';
import TimelineMinimap from './TimelineMinimap';

const BOTTOM_THRESHOLD = 24;
const AT_TAIL_PX = 1;
const UNPIN_REPIN_GRACE_MS = 500;
const JUMP_SHOW_DEBOUNCE_MS = 150;

type ReadingPosition = { key: string | null; offset: number; distance: number; top: number };

function distanceFromBottom(element: HTMLElement) {
  return Math.max(0, element.scrollHeight - element.scrollTop - element.clientHeight);
}
function isAtBottom(element: HTMLElement) {
  return distanceFromBottom(element) <= BOTTOM_THRESHOLD;
}

function isAnchorVisible(record: Element, viewport: DOMRect): boolean {
  const bounds = record.getBoundingClientRect();
  const process = record.closest<HTMLElement>('[data-process-scroll]')?.getBoundingClientRect();
  const top = process ? Math.max(viewport.top, process.top) : viewport.top;
  const bottom = process ? Math.min(viewport.bottom, process.bottom) : viewport.bottom;
  return bounds.bottom > top && bounds.top < bottom;
}

function findVisibleAnchor(element: HTMLElement, viewport: DOMRect): Element | null {
  // 1. Fast O(1) hit-test at the top band of the visible viewport.
  if (typeof document.elementsFromPoint === 'function' && viewport.width > 0 && viewport.height > 0) {
    const x = viewport.left + viewport.width / 2;
    const probes = [
      viewport.top + Math.min(16, viewport.height * 0.15),
      viewport.top + Math.min(64, viewport.height * 0.4),
    ];
    for (const y of probes) {
      for (const hit of document.elementsFromPoint(x, y)) {
        if (!element.contains(hit)) continue;
        const candidate = hit.closest('[data-transcript-anchor]');
        if (candidate && element.contains(candidate) && isAnchorVisible(candidate, viewport)) {
          return candidate;
        }
      }
    }
  }

  const records = element.querySelectorAll<HTMLElement>('[data-transcript-anchor]');
  if (records.length === 0) return null;

  // 2. Binary search over ordered transcript anchors before falling back to linear scan.
  if (records.length > 16) {
    let low = 0;
    let high = records.length - 1;
    let firstVisible = records.length;
    while (low <= high) {
      const mid = (low + high) >> 1;
      const node = records[mid];
      const flowNode = node.closest<HTMLElement>('[data-process-scroll]') ?? node;
      if (flowNode.getBoundingClientRect().bottom > viewport.top) {
        firstVisible = mid;
        high = mid - 1;
      } else {
        low = mid + 1;
      }
    }
    if (firstVisible < records.length) {
      let start = firstVisible;
      while (start > 0 && records[start - 1].contains(records[start])) start -= 1;
      let anchor: Element | null = null;
      for (let index = start; index < records.length; index += 1) {
        const record = records[index];
        if (anchor && !anchor.contains(record)) break;
        if (isAnchorVisible(record, viewport) && (!anchor || anchor.contains(record))) anchor = record;
      }
      if (anchor) return anchor;
    }
  }

  // 3. Linear scan fallback.
  let anchor: Element | null = null;
  for (const record of records) {
    if (anchor && !anchor.contains(record)) break;
    if (isAnchorVisible(record, viewport) && (!anchor || anchor.contains(record))) anchor = record;
  }
  return anchor;
}

/** An explicit inspected record needs no layout reads of earlier, content-visibility-skipped turns. */
function readingPosition(element: HTMLElement, inspected?: Element | null): ReadingPosition {
  const viewport = element.getBoundingClientRect();
  const anchor = inspected ?? findVisibleAnchor(element, viewport);
  return { key: anchor?.getAttribute('data-transcript-anchor') ?? null, offset: anchor ? anchor.getBoundingClientRect().top - viewport.top : 0, distance: element.scrollHeight - element.scrollTop, top: element.scrollTop };
}

function findAnchorByKey(element: HTMLElement, key: string): HTMLElement | undefined {
  for (const record of element.querySelectorAll<HTMLElement>('[data-transcript-anchor]')) {
    if (record.getAttribute('data-transcript-anchor') === key) return record;
  }
  return undefined;
}

function restorePosition(element: HTMLElement, position: ReadingPosition, history = false) {
  const anchor = position.key ? findAnchorByKey(element, position.key) : undefined;
  element.scrollTop = anchor ? element.scrollTop + anchor.getBoundingClientRect().top - element.getBoundingClientRect().top - position.offset : history ? element.scrollHeight - position.distance : position.top;
}

function nestedScrollChain(target: EventTarget | null, boundary: HTMLElement | null): HTMLElement[] {
  const scrollers: HTMLElement[] = [];
  let node: Element | null = target instanceof Element ? target : target instanceof Node ? target.parentElement : null;
  while (node && node !== boundary) {
    if (node instanceof HTMLElement) {
      const overflowY = getComputedStyle(node).overflowY;
      if ((overflowY === 'auto' || overflowY === 'scroll' || overflowY === 'overlay') && node.scrollHeight > node.clientHeight + 1) {
        scrollers.push(node);
      }
    }
    node = node.parentElement;
  }
  return scrollers;
}

function innerAbsorbsScroll(target: EventTarget | null, boundary: HTMLElement | null, deltaY: number): boolean {
  if (deltaY === 0) return false;
  for (const scroller of nestedScrollChain(target, boundary)) {
    const maxScrollTop = scroller.scrollHeight - scroller.clientHeight;
    if (deltaY < 0 && scroller.scrollTop > 1) return true;
    if (deltaY > 0 && scroller.scrollTop < maxScrollTop - 1) return true;
  }
  return false;
}

/** Keep the actual visible record, not concurrent live growth, anchored while an earlier page loads. */
export function useHistoryAnchor(ref: RefObject<HTMLElement | null>, cursor: string | null, loading: boolean, { scope = '', visible = true, onRestore }: { scope?: string; visible?: boolean; onRestore?: () => void } = {}) {
  const pending = useRef<{ position: ReadingPosition; scope: string; trigger: Element | null } | null>(null);
  const state = useRef({ scope, visible, onRestore }); state.current = { scope, visible, onRestore };
  useLayoutEffect(() => {
    const saved = pending.current; const element = ref.current;
    if (!saved) return;
    if (saved.scope !== scope) { pending.current = null; return; }
    if (loading || !visible) return;
    pending.current = null;
    if (!element) return;
    restorePosition(element, saved.position, true);
    state.current.onRestore?.();
    if (saved.trigger && !saved.trigger.isConnected && document.activeElement === document.body) element.focus({ preventScroll: true });
  }, [ref, cursor, loading, scope, visible]);
  useEffect(() => {
    const element = ref.current;
    const moved = () => {
      if (element && pending.current?.scope === state.current.scope && state.current.visible) pending.current.position = readingPosition(element);
    };
    element?.addEventListener('scroll', moved, { passive: true });
    return () => element?.removeEventListener('scroll', moved);
  }, [ref]);
  return useCallback(() => {
    const element = ref.current;
    pending.current = element ? { position: readingPosition(element), scope: state.current.scope, trigger: document.activeElement?.closest('.history-earlier') ? document.activeElement : null } : null;
  }, [ref]);
}

/** `cursor` is the feed's history cursor, not its live-update revision. */
export type EarlierHistory = { cursor: string | null; loading: boolean; disabled?: boolean; error?: string; onLoad: () => void };
export function EarlierButton({ loading, disabled = false, error, onClick }: { loading: boolean; disabled?: boolean; error?: string; onClick: () => void }) {
  return <div className="history-earlier"><Button size="sm" className="full-width" icon={<ArrowUp size={14}/>} busy={loading} onClick={onClick} disabled={loading || disabled}>{loading ? '正在加载…' : error ? '重新加载' : '加载更早记录'}</Button>{error && <Notice tone="error" role="alert" compact detail={error}>更早的记录没有载入，请重试。</Notice>}</div>;
}

function deriveBookmarkScopeKey(memoryKey?: string): string | undefined {
  if (!memoryKey) return undefined;
  try {
    const parsed: unknown = JSON.parse(memoryKey);
    if (Array.isArray(parsed) && parsed.length === 2 && typeof parsed[0] === 'string' && typeof parsed[1] === 'string' && parsed[0] && parsed[1]) {
      return `${parsed[0]}:${parsed[1]}`;
    }
  } catch {
    // Non-JSON memoryKey: rely on an explicit bookmarkScopeKey when provided.
  }
  return undefined;
}

/** Follow new content and viewport resizes until the reader scrolls away or inspects a tool. */
export type ConversationLocation = { key: string; label: string; text?: string; author?: string; observedAt?: number | null };
export function ConversationViewport({ children, changeKey, empty = false, earlier, visible = true, running = false, label = '主对话消息', latestLabel = '查看最新消息', directory = [], searchable = [], locateRequest, scrollToBottomRequest, historyReady = true, memoryKey, scrollRef, bookmarkScopeKey, bookmarkedIds, onJumpToBookmark, overlay }: { children: ReactNode; changeKey: string; empty?: boolean; earlier?: EarlierHistory; visible?: boolean; running?: boolean; label?: string; latestLabel?: string; directory?: ConversationLocation[]; searchable?: ConversationLocation[]; locateRequest?: ConversationLocation & { id: number; retainFocus?: boolean }; scrollToBottomRequest?: number; historyReady?: boolean; memoryKey?: string; scrollRef?: RefObject<HTMLDivElement | null>; bookmarkScopeKey?: string; bookmarkedIds?: readonly string[]; onJumpToBookmark?: (messageId: string) => void; overlay?: ReactNode }) {
  const ref = useRef<HTMLDivElement | null>(null); const content = useRef<HTMLDivElement>(null);
  const setViewportNode = useCallback((node: HTMLDivElement | null) => {
    ref.current = node;
    if (scrollRef) (scrollRef as { current: HTMLDivElement | null }).current = node;
  }, [scrollRef]);
  const bottom = useRef(true); const [following, setFollowing] = useState(true); const [seen, setSeen] = useState(changeKey);
  const seenRef = useRef(seen); seenRef.current = seen;
  const [atBottom, setAtBottom] = useState(true);
  const [showScrollJump, setShowScrollJump] = useState(false);
  // Scroll events also come from focus, resize and our own projections. Only a reading gesture changes intent.
  const scrolling = useRef<'backward' | 'forward' | 'scrollbar' | 'inspect' | null>(null); const touchY = useRef<number | null>(null);
  const lastScrollTop = useRef(0); const restoredTop = useRef<number | null>(null); const requestedHistory = useRef<string | null>(null); const highlighted = useRef<HTMLElement | null>(null);
  const unpinnedAt = useRef(0); const jumpingToBottom = useRef(false); const jumpGuardTimer = useRef<number | undefined>(undefined);
  const restoredMemoryKey = useRef<string | null>(null); const restoreCancelled = useRef(false);
  const highlightTimer = useRef<number | undefined>(undefined);
  const locatedRequest = useRef<number | null>(null); const [locationError, setLocationError] = useState('');
  useEffect(() => () => { window.clearTimeout(highlightTimer.current); window.clearTimeout(jumpGuardTimer.current); }, []);
  const position = useRef<ReadingPosition | null>(null);
  const current = useRef({ visible, empty, changeKey, earlier, memoryKey }); current.current = { visible, empty, changeKey, earlier, memoryKey };
  const saveMemory = useCallback(() => {
    const key = current.current.memoryKey;
    const element = ref.current;
    if (!key || !element || !element.isConnected || element.scrollHeight <= 0) return;
    const pos = bottom.current ? null : (position.current ?? readingPosition(element));
    writeScrollMemory(key, {
      position: pos?.key ? { key: pos.key, offset: pos.offset } : null,
      following: bottom.current,
      seen: seenRef.current,
    });
  }, []);
  const mark = useHistoryAnchor(ref, earlier?.cursor ?? null, earlier?.loading ?? false, { visible, onRestore: () => { scrolling.current = null; if (ref.current) { lastScrollTop.current = ref.current.scrollTop; if (!bottom.current) position.current = readingPosition(ref.current); setAtBottom(isAtBottom(ref.current)); saveMemory(); } } });
  useLayoutEffect(() => { if (!earlier?.loading) requestedHistory.current = null; }, [earlier?.cursor, earlier?.loading, earlier?.error, earlier?.disabled, visible]);
  useEffect(() => {
    if (!visible || empty || atBottom) {
      setShowScrollJump(false);
      return;
    }
    const timer = window.setTimeout(() => setShowScrollJump(true), JUMP_SHOW_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [visible, empty, atBottom]);
  const pin = useCallback(() => {
    const element = ref.current; const state = current.current;
    if (!element || !state.visible) return;
    scrolling.current = null; position.current = null; jumpingToBottom.current = false;
    const maxScrollTop = state.empty ? 0 : Math.max(0, element.scrollHeight - element.clientHeight);
    if (Math.abs(element.scrollTop - maxScrollTop) > 0.5) {
      element.scrollTop = state.empty ? 0 : element.scrollHeight;
    }
    lastScrollTop.current = element.scrollTop;
    setAtBottom(true); setSeen(state.changeKey); seenRef.current = state.changeKey;
  }, []);
  const keep = useCallback(() => {
    const element = ref.current;
    if (current.current.visible && element) {
      if (position.current) {
        const top = element.scrollTop; restorePosition(element, position.current);
        if (element.scrollTop !== top) {
          restoredTop.current = element.scrollTop;
          lastScrollTop.current = element.scrollTop;
        }
      }
      setAtBottom(isAtBottom(element));
    }
  }, []);
  const pause = useCallback((gesture: typeof scrolling.current = 'inspect', inspected?: Element | null) => {
    restoreCancelled.current = true;
    jumpingToBottom.current = false;
    window.clearTimeout(jumpGuardTimer.current);
    scrolling.current = gesture;
    if (!current.current.empty && current.current.visible) {
      if (bottom.current || gesture === 'backward') unpinnedAt.current = Date.now();
      const element = ref.current; position.current = element ? readingPosition(element, inspected) : null;
      bottom.current = false; setFollowing(false);
      saveMemory();
    }
  }, [saveMemory]);
  const handleMinimapScrubStart = useCallback(() => {
    pause('scrollbar');
  }, [pause]);
  const handleMinimapNavigate = useCallback((target: HTMLElement | null, targetScrollTop: number) => {
    restoreCancelled.current = true;
    jumpingToBottom.current = false;
    window.clearTimeout(jumpGuardTimer.current);
    scrolling.current = 'scrollbar';
    const element = ref.current;
    if (!current.current.empty && current.current.visible && element) {
      unpinnedAt.current = Date.now();
      const anchor = target
        ? (target.matches('[data-transcript-anchor]')
          ? target
          : target.querySelector<HTMLElement>('[data-transcript-anchor]') ?? target.closest<HTMLElement>('[data-transcript-anchor]'))
        : null;
      position.current = {
        key: anchor?.getAttribute('data-transcript-anchor') ?? null,
        offset: 20,
        distance: Math.max(0, element.scrollHeight - targetScrollTop),
        top: targetScrollTop,
      };
      bottom.current = false;
      setFollowing(false);
      saveMemory();
    }
  }, [saveMemory]);
  const resolvedBookmarkScopeKey = bookmarkScopeKey ?? deriveBookmarkScopeKey(memoryKey);
  const requestEarlier = useCallback((retry = false) => {
    const history = current.current.earlier; const element = ref.current;
    if (!current.current.visible || document.visibilityState === 'hidden' || !element || element.closest('[hidden], [inert]') || !history?.cursor || history.loading || history.disabled || !retry && (history.error || requestedHistory.current === history.cursor)) return;
    requestedHistory.current = history.cursor;
    pause(); mark(); history.onLoad();
  }, [mark, pause]);
  const loadNearStart = useCallback(() => {
    const element = ref.current;
    if (element && element.scrollTop <= Math.max(160, Math.min(400, element.clientHeight * 0.6))) requestEarlier();
  }, [requestEarlier]);
  function jump() {
    restoreCancelled.current = true;
    const element = ref.current;
    bottom.current = true; setFollowing(true); scrolling.current = null; position.current = null;
    setAtBottom(true); setSeen(current.current.changeKey); seenRef.current = current.current.changeKey;
    if (element && current.current.visible) {
      const targetTop = current.current.empty ? 0 : element.scrollHeight;
      const reduced = motionReduced();
      if (typeof element.scrollTo === 'function') {
        jumpingToBottom.current = !reduced;
        window.clearTimeout(jumpGuardTimer.current);
        if (!reduced) {
          jumpGuardTimer.current = window.setTimeout(() => { jumpingToBottom.current = false; }, 500);
        }
        element.scrollTo({ top: targetTop, behavior: reduced ? 'auto' : 'smooth' });
      } else {
        element.scrollTop = targetTop;
        lastScrollTop.current = element.scrollTop;
      }
      saveMemory();
    }
    element?.focus({ preventScroll: true });
  }
  useEffect(() => {
    restoredMemoryKey.current = null;
    restoreCancelled.current = false;
  }, [memoryKey]);
  useLayoutEffect(() => {
    if (!memoryKey || !visible || !historyReady || restoredMemoryKey.current === memoryKey || restoreCancelled.current) return;
    restoredMemoryKey.current = memoryKey;
    const saved = readScrollMemory(memoryKey);
    if (!saved) return;
    if (saved.following) {
      bottom.current = true; setFollowing(true); setSeen(changeKey); seenRef.current = changeKey;
      pin();
      return;
    }
    bottom.current = false; setFollowing(false); setSeen(saved.seen); seenRef.current = saved.seen;
    const element = ref.current;
    if (!element || !saved.position) return;
    const anchor = findAnchorByKey(element, saved.position.key);
    if (!anchor) return;
    const savedPosition: ReadingPosition = { key: saved.position.key, offset: saved.position.offset, distance: 0, top: element.scrollTop };
    restorePosition(element, savedPosition);
    restoredTop.current = element.scrollTop;
    lastScrollTop.current = element.scrollTop;
    position.current = readingPosition(element, anchor);
    setAtBottom(isAtBottom(element));
  }, [memoryKey, visible, historyReady, changeKey, pin]);
  const wasVisible = useRef(visible);
  useLayoutEffect(() => {
    if (wasVisible.current && !visible) saveMemory();
    wasVisible.current = visible;
  }, [visible, saveMemory]);
  useLayoutEffect(() => () => { saveMemory(); }, [saveMemory]);
  const lastScrollToBottomRequest = useRef(scrollToBottomRequest ?? 0);
  useLayoutEffect(() => {
    const nextRequest = scrollToBottomRequest ?? 0;
    if (nextRequest === 0 || nextRequest === lastScrollToBottomRequest.current || !visible) return;
    lastScrollToBottomRequest.current = nextRequest;
    restoreCancelled.current = true;
    jumpingToBottom.current = false;
    window.clearTimeout(jumpGuardTimer.current);
    scrolling.current = null;
    position.current = null;
    bottom.current = true;
    setFollowing(true);
    setAtBottom(true);
    pin();
    saveMemory();
    let raf2 = 0;
    const raf1 = window.requestAnimationFrame(() => {
      if (!bottom.current || !current.current.visible) return;
      pin();
      saveMemory();
      raf2 = window.requestAnimationFrame(() => {
        if (!bottom.current || !current.current.visible) return;
        pin();
        saveMemory();
      });
    });
    return () => {
      window.cancelAnimationFrame(raf1);
      if (raf2) window.cancelAnimationFrame(raf2);
    };
  }, [scrollToBottomRequest, visible, pin, saveMemory]);
  useLayoutEffect(() => {
    if (!visible) return;
    if (empty) { bottom.current = true; setFollowing(true); }
    if (bottom.current) pin(); else keep();
  }, [changeKey, empty, visible, following, pin, keep]);
  useEffect(() => {
    const element = ref.current;
    const end = () => { scrolling.current = null; jumpingToBottom.current = false; window.clearTimeout(jumpGuardTimer.current); };
    const onPageScroll = (event: Event) => {
      const detail = (event as CustomEvent<ConversationPageScrollDetail>).detail;
      if (!detail) return;
      restoreCancelled.current = true;
      if (detail.key === 'PageUp') {
        pause('backward');
        loadNearStart();
      } else if (detail.key === 'PageDown') {
        scrolling.current = 'forward';
      }
    };
    let resizeRaf: number | null = null;
    const flushResize = () => {
      resizeRaf = null;
      if (bottom.current) pin();
      else keep();
    };
    const observer = typeof ResizeObserver === 'undefined'
      ? null
      : new ResizeObserver(entries => {
          // Real browsers always pass ResizeObserverEntry[]; coalesce streaming height bursts into
          // one requestAnimationFrame pass to prevent multiple layout read/write cycles per frame.
          if (!Array.isArray(entries)) {
            flushResize();
            return;
          }
          if (resizeRaf !== null) return;
          resizeRaf = window.requestAnimationFrame(flushResize);
        });
    if (element) observer?.observe(element);
    if (content.current) observer?.observe(content.current);
    element?.addEventListener('scrollend', end);
    element?.addEventListener(CONVERSATION_PAGE_SCROLL_EVENT, onPageScroll);
    return () => {
      if (resizeRaf !== null) {
        window.cancelAnimationFrame(resizeRaf);
        resizeRaf = null;
      }
      observer?.disconnect();
      element?.removeEventListener('scrollend', end);
      element?.removeEventListener(CONVERSATION_PAGE_SCROLL_EVENT, onPageScroll);
    };
  }, [pin, keep, pause, loadNearStart]);
  const unread = !following && seen !== changeKey;
  function locate(item: ConversationLocation, retainFocus: boolean) {
    const viewport = ref.current; const target = [...viewport?.querySelectorAll<HTMLElement>('[data-transcript-anchor]') ?? []].find(node => node.dataset.transcriptAnchor === item.key);
    if (viewport && target) {
      pause('inspect');
      for (let parent = target.parentElement; parent && parent !== viewport; parent = parent.parentElement) {
        if (parent instanceof HTMLDetailsElement) parent.open = true;
        if ((parent.hasAttribute('data-activity-children') || parent.classList.contains('activity-group-items')) && parent.hidden) {
          const trigger = parent.parentElement?.querySelector<HTMLButtonElement>(':scope > .activity-trigger');
          if (trigger?.getAttribute('aria-expanded') === 'false') trigger.click();
        }
      }
      // Process sections keep their anchors mounted. Expand them first, then locate inside their bounded readers.
      window.requestAnimationFrame(() => {
        if (!current.current.visible || ref.current !== viewport || !target.isConnected) return;
        for (let parent = target.parentElement; parent && parent !== viewport; parent = parent.parentElement) {
          if (parent.hasAttribute('data-process-scroll')) parent.scrollTop += target.getBoundingClientRect().top - parent.getBoundingClientRect().top - 12;
        }
        const searchPanel = retainFocus ? viewport.closest('.chat-main')?.querySelector<HTMLElement>('.conversation-directory nav') : null;
        const inset = searchPanel ? Math.max(16, searchPanel.getBoundingClientRect().bottom - viewport.getBoundingClientRect().top + 12) : 16;
        pause('inspect', target); viewport.scrollTop += target.getBoundingClientRect().top - viewport.getBoundingClientRect().top - inset;
        position.current = readingPosition(viewport, target); setAtBottom(isAtBottom(viewport));
        window.clearTimeout(highlightTimer.current); highlighted.current?.removeAttribute('data-conversation-match');
        target.setAttribute('data-conversation-match', 'true'); highlighted.current = target;
        highlightTimer.current = window.setTimeout(() => { target.removeAttribute('data-conversation-match'); highlighted.current = null; }, 2200);
        if (!retainFocus) viewport.focus({ preventScroll: true });
      });
    }
  }
  useEffect(() => {
    if (!locateRequest || locatedRequest.current === locateRequest.id || !visible || !historyReady) return;
    const found = [...ref.current?.querySelectorAll<HTMLElement>('[data-transcript-anchor]') ?? []].some(node => node.dataset.transcriptAnchor === locateRequest.key);
    if (found) { locatedRequest.current = locateRequest.id; setLocationError(''); locate(locateRequest, !!locateRequest.retainFocus); return; }
    if (earlier?.loading || earlier?.disabled) return;
    if (earlier?.error) { setLocationError('更早的记录没有载入，重试后再定位。'); return; }
    if (earlier?.cursor) { setLocationError(''); requestEarlier(); }
    else { locatedRequest.current = locateRequest.id; setLocationError('当前对话里找不到这条消息，请重新搜索。'); }
  }, [locateRequest, visible, historyReady, changeKey, earlier?.cursor, earlier?.loading, earlier?.disabled, earlier?.error, requestEarlier]);
  // Alt+↑ / Alt+↓ keyboard turn stepping between user messages (guarded by !isEditableTarget and no open dialog).
  useEffect(() => {
    if (!visible || empty) return;
    let flashTimer: number | undefined;
    let flashedNode: HTMLElement | null = null;

    const isEditable = (target: EventTarget | null): boolean => {
      if (!(target instanceof Element)) return false;
      if (target instanceof HTMLElement && target.isContentEditable) return true;
      return Boolean(
        target.closest(
          'input, textarea, select, [contenteditable]:not([contenteditable="false"]), [role="textbox"], [role="combobox"], [role="spinbutton"], [role="slider"]',
        ),
      );
    };

    const hasOpenDialog = (): boolean => {
      for (const dialog of document.querySelectorAll<HTMLElement>('dialog[open], [role="dialog"]')) {
        if (dialog.closest('[hidden], [inert]')) continue;
        const style = window.getComputedStyle(dialog);
        if (style.display !== 'none' && style.visibility !== 'hidden') return true;
      }
      return false;
    };

    const onKeyDown = (event: KeyboardEvent) => {
      if (!event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
      if (event.key !== 'ArrowUp' && event.key !== 'ArrowDown') return;
      if (event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      if (isEditable(event.target)) return;
      if (event.target instanceof Element && event.target.closest('[data-shortcut-scope="canvas"], .ds-canvas-wrap')) return;
      if (hasOpenDialog()) return;

      const element = ref.current;
      if (!element || !element.isConnected || element.closest('[hidden], [inert]')) return;

      const userTurns = [...element.querySelectorAll<HTMLElement>('.chat-message.user, [data-role="user"]')]
        .filter(node => !node.closest('[hidden], [inert]') && !node.parentElement?.closest('.chat-message.user, [data-role="user"]'));
      if (userTurns.length === 0) return;

      const viewportRect = element.getBoundingClientRect();
      const scrollTop = element.scrollTop;
      const positions = userTurns.map(node => ({
        node,
        top: node.getBoundingClientRect().top - viewportRect.top + scrollTop,
      }));

      let chosen: { node: HTMLElement; top: number } | undefined;
      if (event.key === 'ArrowUp') {
        for (let i = positions.length - 1; i >= 0; i--) {
          if (positions[i].top < scrollTop + 8) {
            chosen = positions[i];
            break;
          }
        }
        chosen ??= positions[0];
      } else {
        chosen = positions.find(entry => entry.top > scrollTop + 28) ?? positions[positions.length - 1];
      }
      if (!chosen) return;

      event.preventDefault();
      const maxScroll = Math.max(0, element.scrollHeight - element.clientHeight);
      const targetTop = Math.max(0, Math.min(maxScroll, chosen.top - 20));
      handleMinimapNavigate(chosen.node, targetTop);

      const reduced = motionReduced();
      if (typeof element.scrollTo === 'function') {
        element.scrollTo({ top: targetTop, behavior: reduced ? 'auto' : 'smooth' });
      } else {
        element.scrollTop = targetTop;
      }

      if (flashedNode) flashedNode.classList.remove('message-jump-flash');
      window.clearTimeout(flashTimer);
      chosen.node.classList.remove('message-jump-flash');
      void chosen.node.offsetWidth;
      chosen.node.classList.add('message-jump-flash');
      flashedNode = chosen.node;
      flashTimer = window.setTimeout(() => {
        flashedNode?.classList.remove('message-jump-flash');
        flashedNode = null;
      }, 950);
    };

    window.addEventListener('keydown', onKeyDown);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      window.clearTimeout(flashTimer);
      flashedNode?.classList.remove('message-jump-flash');
    };
  }, [visible, empty, handleMinimapNavigate]);
  return <div className={`conversation-viewport-wrap chat-viewport-shell${empty ? ' empty' : ''}${visible && overlay ? ' has-inspector-overlay' : ''}`}>
    <div className="conversation-viewport-stage">
      {locationError && <Notice compact tone="warning">{locationError}{earlier?.error && <Button size="sm" variant="quiet" disabled={earlier.loading || earlier.disabled} onClick={() => requestEarlier(true)}>重试</Button>}</Notice>}
      <ConversationFind viewport={ref} visible={visible} directory={directory} searchable={searchable} earlier={earlier} onEarlier={requestEarlier} onLocate={locate} onInspect={pause} bookmarkedIds={bookmarkedIds} onJumpToBookmark={onJumpToBookmark}/>
      <div className="conversation-viewport" ref={setViewportNode} role="region" tabIndex={0} aria-label={label} onScroll={event => {
      if (event.target !== event.currentTarget) return;
      const element = event.currentTarget;
      const previousTop = lastScrollTop.current; lastScrollTop.current = element.scrollTop;
      const restored = restoredTop.current === element.scrollTop; restoredTop.current = null;
      const dist = distanceFromBottom(element);
      if (visible) {
        if (jumpingToBottom.current) {
          if (dist <= BOTTOM_THRESHOLD) {
            jumpingToBottom.current = false;
            window.clearTimeout(jumpGuardTimer.current);
            setAtBottom(true);
          }
        } else {
          setAtBottom(dist <= BOTTOM_THRESHOLD);
        }
      }
      if (restored) return;
      if (!visible || !scrolling.current) return;
      const movingDown = element.scrollTop > previousTop + 0.5;
      const cooling = Date.now() - unpinnedAt.current < UNPIN_REPIN_GRACE_MS;
      const backwards = scrolling.current === 'backward' || scrolling.current === 'scrollbar' && element.scrollTop < previousTop;
      const forward = scrolling.current === 'forward' || scrolling.current === 'scrollbar';
      const canRepin = dist <= AT_TAIL_PX || (movingDown && !cooling && dist <= BOTTOM_THRESHOLD);
      bottom.current = empty || forward && canRepin;
      position.current = bottom.current ? null : readingPosition(element);
      setFollowing(bottom.current);
      if (bottom.current) {
        scrolling.current = null;
        setSeen(changeKey); seenRef.current = changeKey;
        setAtBottom(true);
      }
      saveMemory();
      if (backwards) loadNearStart();
    }} onScrollCapture={event => {
      if (visible && !bottom.current && event.target instanceof HTMLElement && event.target.hasAttribute('data-process-scroll') && ref.current) {
        position.current = readingPosition(ref.current);
        saveMemory();
      }
    }} onClickCapture={event => { const trigger = (event.target as Element).closest('button[aria-expanded], summary'); if (trigger) pause('inspect', trigger.closest('[data-transcript-anchor]')); }}
    onFocusCapture={event => { if (event.target !== ref.current) pause('inspect', (event.target as Element).closest('[data-transcript-anchor]')); }}
    onWheelCapture={event => {
      if (event.deltaY === 0) return;
      restoreCancelled.current = true;
      if (innerAbsorbsScroll(event.target, ref.current, event.deltaY)) { pause(); return; }
      if (event.deltaY < 0) { pause('backward'); loadNearStart(); }
      else if (event.deltaY > 0) scrolling.current = 'forward';
    }}
    onTouchStart={event => { touchY.current = event.touches[0]?.clientY ?? null; }}
    onTouchMove={event => {
      const next = event.touches[0]?.clientY;
      if (next === undefined || touchY.current === null) { touchY.current = next ?? null; return; }
      const deltaY = touchY.current - next;
      restoreCancelled.current = true;
      if (innerAbsorbsScroll(event.target, ref.current, deltaY)) pause();
      else if (next > touchY.current) { pause('backward'); loadNearStart(); }
      else if (next < touchY.current) scrolling.current = 'forward';
      touchY.current = next;
    }}
    onPointerDownCapture={event => {
      if (event.target === ref.current && ref.current) {
        const el = ref.current;
        const scrollbarBand = Math.max(16, el.offsetWidth - el.clientWidth);
        if (event.clientX >= el.getBoundingClientRect().right - scrollbarBand) pause('scrollbar');
      } else {
        // Pin the pressed record before native focus or a process fold can move its click target.
        const target = event.target as Element; const anchor = target.closest('[data-transcript-anchor]');
        if (anchor) pause('inspect', anchor); else if (target.closest('pre, .diff-scroll')) pause();
      }
    }}
    onKeyDownCapture={event => {
      const backwards = ['PageUp', 'Home', 'ArrowUp'].includes(event.key);
      if (event.target === ref.current && (backwards || ['PageDown', 'End', 'ArrowDown', ' '].includes(event.key))) {
        restoreCancelled.current = true;
        if (backwards || event.key === ' ' && event.shiftKey) { pause('backward'); loadNearStart(); }
        else scrolling.current = 'forward';
      }
      else if (backwards && (event.target as Element).closest('pre, .diff-scroll')) pause();
    }}>
      <div className="conversation-content" ref={content}>{earlier?.cursor && <EarlierButton loading={earlier.loading} disabled={earlier.disabled} error={earlier.error} onClick={() => requestEarlier(true)}/>}{children}</div>
      </div>
      <TimelineMinimap
        scrollContainerRef={ref}
        running={running}
        scopeKey={resolvedBookmarkScopeKey}
        visible={visible && !empty}
        onScrubStart={handleMinimapScrubStart}
        onNavigate={handleMinimapNavigate}
      />
      <div className={`conversation-latest${unread ? ' has-updates' : ''}${running ? ' is-running' : ''}`} hidden={!visible || empty || !showScrollJump}>
        <Hint label={latestLabel} side="top"><button type="button" className="jump-latest" aria-label={latestLabel} onClick={jump}>
          <ArrowDown size={16} aria-hidden/>
        </button></Hint>
        <span className="sr-only" role="status">{running ? '正在运行' : unread ? '有新动态' : ''}</span>
      </div>
    </div>
    {visible && overlay}
  </div>;
}

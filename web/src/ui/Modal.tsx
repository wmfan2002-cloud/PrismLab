import { createContext, useContext, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { X } from 'lucide-react';
import { useLabWork } from '../labActivity';
import { IconButton } from './Button';
import { isHintDismissal } from './Hint';

const FOCUSABLE = 'button:not(:disabled), input:not(:disabled), textarea:not(:disabled), select:not(:disabled), summary, a[href], [tabindex="0"]';
const EDITABLE_TARGET = 'input, textarea, select, [contenteditable="true"]';
const MENU_ANCESTOR = '[role="menu"], .navigation-menu-panel';
const scrollLocks = new Set<HTMLElement>();
const handledEscapeEvents = new WeakSet<KeyboardEvent>();
const ANCHOR_SLOTS = ['1', '2', '3'] as const;
const activeAnchorSlots = new Map<string, HTMLElement>();
const ModalNestingContext = createContext<{ depth: number; active: boolean }>({ depth: 0, active: true });

function readAncestorState(anchor: HTMLElement | null): { hidden: boolean; inert: boolean } {
  let hidden = false;
  let inert = false;
  for (let current = anchor?.parentElement ?? null; current; current = current.parentElement) {
    if (current.hidden) hidden = true;
    if (current.inert) inert = true;
  }
  return { hidden, inert };
}

type AnchorPlacement = {
  slot: (typeof ANCHOR_SLOTS)[number];
  side: 'above' | 'below' | 'overlap';
  align: 'start' | 'end' | 'edge-end';
  maxHeightStep: number;
};

function acquireAnchorSlot(anchor: HTMLElement): (typeof ANCHOR_SLOTS)[number] {
  for (const slot of ANCHOR_SLOTS) {
    if (activeAnchorSlots.get(slot) === anchor) return slot;
  }
  for (const slot of ANCHOR_SLOTS) {
    if (!activeAnchorSlots.has(slot)) {
      activeAnchorSlots.set(slot, anchor);
      anchor.dataset.modalAnchor = slot;
      return slot;
    }
  }
  const fallback = ANCHOR_SLOTS[ANCHOR_SLOTS.length - 1];
  const previous = activeAnchorSlots.get(fallback);
  if (previous && previous !== anchor && previous.dataset.modalAnchor === fallback) delete previous.dataset.modalAnchor;
  activeAnchorSlots.set(fallback, anchor);
  anchor.dataset.modalAnchor = fallback;
  return fallback;
}

function releaseAnchorSlot(slot: (typeof ANCHOR_SLOTS)[number], anchor: HTMLElement) {
  if (activeAnchorSlots.get(slot) === anchor) activeAnchorSlots.delete(slot);
  if (anchor.dataset.modalAnchor === slot) delete anchor.dataset.modalAnchor;
}

/** Shared by modal and drawer focus traps, including panels kept mounted for cached content. */
export function visibleControl(element: HTMLElement) {
  for (let current: HTMLElement | null = element; current; current = current.parentElement) {
    if (current.hidden || current.inert || getComputedStyle(current).display === 'none' || getComputedStyle(current).visibility === 'hidden') return false;
    if (current instanceof HTMLDetailsElement && !current.open && !current.querySelector('summary')?.contains(element)) return false;
  }
  return true;
}

/**
 * Accessible dialog: labelled by its title, focuses `[data-autofocus]` (or the first control), traps Tab, closes on
 * Escape unless `closeDisabled` (an unresolved request), and restores focus to the opener. Only the top-most dialog
 * reacts to keys, so nested dialogs work. Form/mutation dialogs register `'dialog'` work by default to lock shell
 * navigation while open; read-only/non-blocking dialogs opt out via `trackWork={false}`.
 */
export function Modal({ title, subtitle, actions, children, onClose, closeDisabled = false, wide = false, trackWork = true, active = true, className = '', anchor, anchorMinHeight, anchorAlign = 'start', restoreFocusTo, dismissButton = true }: {
  title: string; children: ReactNode; onClose: () => void; closeDisabled?: boolean; wide?: boolean; trackWork?: boolean; className?: string;
  subtitle?: ReactNode; actions?: ReactNode;
  /** Short confirmations omit the header close button; Cancel and Escape still dismiss them. */
  dismissButton?: boolean;
  /** Keep a nested form's state while temporarily releasing its display, focus and navigation locks. */
  active?: boolean;
  /** A focused choice beside its trigger on desktop; the same dialog becomes a sheet on small screens. */
  anchor?: HTMLElement | null;
  /** A long desktop choice may overlap its trigger when neither side offers this much room. */
  anchorMinHeight?: number;
  /** Preferred horizontal alignment against the anchor trigger ('start' opens rightward; 'end' opens leftward). */
  anchorAlign?: 'start' | 'end';
  /** A suspended form can keep its original opener across a trip to another page. */
  restoreFocusTo?: HTMLElement | null;
}) {
  const parentModal = useContext(ModalNestingContext);
  const depth = parentModal.depth + 1;
  const placeholderRef = useRef<HTMLSpanElement>(null);
  const backdropRef = useRef<HTMLDivElement>(null);
  const [ancestorState, setAncestorState] = useState<{ hidden: boolean; inert: boolean }>({ hidden: false, inert: false });
  const effectiveActive = active && parentModal.active && !ancestorState.hidden;
  const effectiveInert = !effectiveActive || ancestorState.inert;
  const nesting = useMemo(() => ({ depth, active: effectiveActive }), [depth, effectiveActive]);
  useLabWork(title, 'dialog', trackWork && active && parentModal.active);
  const labelId = useId();
  const ref = useRef<HTMLDivElement>(null);
  const close = useRef(onClose); close.current = onClose;
  const blocked = useRef(closeDisabled); blocked.current = closeDisabled;
  const restoreFocusRef = useRef(restoreFocusTo); restoreFocusRef.current = restoreFocusTo;
  const originalOpener = useRef<HTMLElement | null>(null); const capturedOpener = useRef(false);
  const [placement, setPlacement] = useState<AnchorPlacement>();
  const syncAncestors = () => {
    const next = readAncestorState(placeholderRef.current);
    setAncestorState(current =>
      current.hidden === next.hidden && current.inert === next.inert ? current : next,
    );
  };
  useLayoutEffect(syncAncestors);
  useLayoutEffect(() => {
    const node = placeholderRef.current;
    if (!node || typeof MutationObserver === 'undefined') return;
    const observer = new MutationObserver(syncAncestors);
    for (let current = node.parentElement; current && current !== document.documentElement; current = current.parentElement) {
      observer.observe(current, { attributes: true, attributeFilter: ['hidden', 'inert'] });
    }
    return () => observer.disconnect();
  }, []);
  useLayoutEffect(() => {
    if (!effectiveActive || readAncestorState(placeholderRef.current).hidden) return;
    if (!capturedOpener.current) {
      originalOpener.current = document.activeElement as HTMLElement | null;
      capturedOpener.current = true;
    }
    const backdrop = backdropRef.current;
    if (!backdrop || backdrop.parentElement !== document.body) return;
    // React mounts child portals before parent portals; keep deeper dialogs after shallower ones in document.body
    // so visual stacking and top()-dialog resolution match the React nesting order.
    let insertAfter: HTMLElement | null = null;
    for (let sibling = backdrop.nextElementSibling; sibling; sibling = sibling.nextElementSibling) {
      if (sibling instanceof HTMLElement && sibling.classList.contains('modal-backdrop')) {
        const siblingDepth = Number(sibling.dataset.modalDepth ?? '0');
        if (siblingDepth < depth) insertAfter = sibling;
      }
    }
    if (insertAfter) insertAfter.after(backdrop);
  }, [effectiveActive, depth]);
  useLayoutEffect(() => {
    if (!effectiveActive || !anchor) { setPlacement(undefined); return; }
    const panel = ref.current!;
    const initialBounds = anchor.getBoundingClientRect();
    if (!initialBounds.width && !initialBounds.height) { setPlacement(undefined); return; }
    const slot = acquireAnchorSlot(anchor);
    function position() {
      if (!anchor?.isConnected || window.matchMedia('(max-width: 760px)').matches) { setPlacement(undefined); return; }
      const trigger = anchor.getBoundingClientRect();
      // An unmounted/hidden trigger must not strand a dialog at the corner of the screen.
      if (!trigger.width && !trigger.height) { setPlacement(undefined); return; }
      const bounds = panel.getBoundingClientRect(); const gap = 8; const edge = 16;
      const above = trigger.top - gap - edge; const below = window.innerHeight - trigger.bottom - gap - edge;
      const preferredHeight = Math.min(anchorMinHeight ?? 0, window.innerHeight - edge * 2);
      const overlap = preferredHeight > Math.max(above, below);
      const up = above >= bounds.height || above > below;
      const side: AnchorPlacement['side'] = overlap ? 'overlap' : up ? 'above' : 'below';
      const rawMaxHeight = overlap ? window.innerHeight - edge * 2 : Math.max(160, up ? above : below);
      const maxHeightStep = overlap ? 0 : Math.min(880, Math.max(160, Math.floor(rawMaxHeight / 40) * 40));
      const align: AnchorPlacement['align'] = anchorAlign === 'end'
        ? (trigger.right - bounds.width >= edge ? 'end' : trigger.left + bounds.width <= window.innerWidth - edge ? 'start' : 'edge-end')
        : (trigger.left + bounds.width <= window.innerWidth - edge
          ? 'start'
          : trigger.right - bounds.width >= edge
            ? 'end'
            : 'edge-end');
      setPlacement(current => current?.slot === slot && current.side === side && current.align === align && current.maxHeightStep === maxHeightStep
        ? current
        : { slot, side, align, maxHeightStep });
    }
    position();
    const observer = new ResizeObserver(position); observer.observe(panel); observer.observe(anchor);
    window.addEventListener('resize', position); window.addEventListener('scroll', position, true);
    return () => { observer.disconnect(); window.removeEventListener('resize', position); window.removeEventListener('scroll', position, true); releaseAnchorSlot(slot, anchor); };
  }, [effectiveActive, anchor, anchorMinHeight, anchorAlign]);
  useEffect(() => {
    if (!effectiveActive) return;
    if (!capturedOpener.current) { originalOpener.current = document.activeElement as HTMLElement | null; capturedOpener.current = true; }
    const dialog = ref.current!;
    let composing = false;
    const onCompositionStart = () => { composing = true; };
    const onCompositionEnd = () => { composing = false; };
    const top = () => [...document.querySelectorAll<HTMLElement>('[role="dialog"][aria-modal="true"]')].filter(visibleControl).at(-1);
    const controls = () => Array.from(dialog.querySelectorAll<HTMLElement>(FOCUSABLE)).filter(visibleControl);
    const preferred = dialog.querySelector<HTMLElement>('[data-autofocus]');
    const initial = (preferred && visibleControl(preferred) && !preferred.matches(':disabled')) ? preferred : (controls()[0] ?? dialog);
    if (top() === dialog) initial.focus();
    const onCaptureKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.repeat || event.ctrlKey || event.altKey || event.metaKey) return;
      if (composing || event.isComposing || event.keyCode === 229) return;
      if (blocked.current || top() !== dialog) return;
      // An open Hint tooltip inside the same dialog stops Escape propagation in Radix's capture listener
      // (Hint.tsx:23-24). Claim Escape first so a single press closes the dialog without breaking inner inputs/menus.
      if (!document.querySelector('.control-hint:not([data-state="closed"])')) return;
      const target = event.target instanceof Element ? event.target : null;
      if (!target || target.closest('[role="dialog"]') !== dialog) return;
      if (target.matches(EDITABLE_TARGET) || target.closest(MENU_ANCESTOR)) return;
      handledEscapeEvents.add(event);
      event.preventDefault();
      close.current();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (top() !== dialog) return;
      if (event.key === 'Escape') {
        if (handledEscapeEvents.has(event) || blocked.current) return;
        if (event.repeat || event.ctrlKey || event.altKey || event.metaKey) return;
        if (composing || event.isComposing || event.keyCode === 229) return;
        if (event.defaultPrevented && !isHintDismissal(event)) return;
        event.preventDefault();
        event.stopPropagation();
        close.current();
        return;
      }
      if (event.key === 'Tab') {
        const elements = controls(); const first = elements[0]; const last = elements[elements.length - 1];
        if (!first) { event.preventDefault(); dialog.focus(); }
        else if (event.shiftKey && (document.activeElement === first || !dialog.contains(document.activeElement))) { event.preventDefault(); last.focus(); }
        else if (!event.shiftKey && (document.activeElement === last || !dialog.contains(document.activeElement))) { event.preventDefault(); first.focus(); }
      }
    };
    scrollLocks.add(dialog);
    document.body.setAttribute('data-modal-scroll-lock', 'true');
    dialog.addEventListener('compositionstart', onCompositionStart, true);
    dialog.addEventListener('compositionend', onCompositionEnd, true);
    window.addEventListener('keydown', onCaptureKey, true);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      dialog.removeEventListener('compositionstart', onCompositionStart, true);
      dialog.removeEventListener('compositionend', onCompositionEnd, true);
      window.removeEventListener('keydown', onCaptureKey, true);
      document.removeEventListener('keydown', onKeyDown);
      scrollLocks.delete(dialog);
      if (!scrollLocks.size) document.body.removeAttribute('data-modal-scroll-lock');
      const target = restoreFocusRef.current;
      const opener = target?.isConnected ? target : originalOpener.current;
      if (opener?.isConnected && visibleControl(opener)) opener.focus();
    };
  }, [effectiveActive]);
  const content = <div ref={backdropRef} hidden={!effectiveActive} inert={effectiveInert} data-active={effectiveActive ? 'true' : 'false'} data-modal-depth={depth} className={`modal-backdrop${anchor ? ' anchored-backdrop' : ''}`} onMouseDown={event => { if (effectiveActive && !effectiveInert && anchor && event.target === event.currentTarget && !closeDisabled) onClose(); }}><div ref={ref} role={effectiveActive ? 'dialog' : undefined} aria-modal={effectiveActive ? 'true' : undefined} aria-labelledby={labelId} tabIndex={-1} data-size={wide ? 'wide' : 'default'} data-anchor-slot={placement?.slot} data-anchor-side={placement?.side} data-anchor-align={placement?.align} data-anchor-max-h={placement ? (placement.maxHeightStep === 0 ? 'full' : String(placement.maxHeightStep)) : undefined} className={['modal', wide && 'wide', anchor && 'anchored-choice', className].filter(Boolean).join(' ')}>
    <header className={`modal-header${actions ? ' with-actions' : ''}`}><div className="modal-header-text"><h2 id={labelId}>{title}</h2>{subtitle && <div className="modal-subtitle">{subtitle}</div>}</div><div className="modal-header-actions">{actions}{dismissButton && <IconButton label="关闭对话框" icon={<X size={18}/>} onClick={onClose} disabled={closeDisabled}/>}</div></header><ModalNestingContext.Provider value={nesting}>{children}</ModalNestingContext.Provider>
  </div></div>;
  return typeof document !== 'undefined'
    ? <><span ref={placeholderRef} className="modal-portal-anchor" hidden aria-hidden="true"/>{createPortal(content, document.body)}</>
    : content;
}

/** Footer bar of a dialog: an optional quiet context line on the left, actions on the right. */
export function ModalFooter({ context, children, className = '' }: { context?: ReactNode; children: ReactNode; className?: string }) {
  return <footer className={`modal-footer ${className}`.trim()}>{context && <span className="footer-context">{context}</span>}{children}</footer>;
}

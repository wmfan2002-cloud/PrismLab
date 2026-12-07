import { useLayoutEffect, useRef, useState, type FocusEvent, type KeyboardEvent, type RefObject } from 'react';
import type { MaterialRef, MaterialView } from './types';

export type PdfZoom = 'fit' | '0.75' | '1' | '1.25' | '1.5' | '2';
export type ReadingPosition = { top: number; left: number; anchor?: number; offset?: number };
/** Window-local reader state, never part of a material write, task input or export. */
export type MaterialReadingState = {
  key: string;
  material?: MaterialView;
  preview?: { blob: Blob; text: string | null };
  pdf?: { page: number; zoom: PdfZoom };
  positions: Record<string, ReadingPosition>;
};

export function materialReadingKey(projectId: string, conversationId: string | undefined, material: MaterialRef) {
  return JSON.stringify([projectId, conversationId ?? 'default', material.material_id, material.version]);
}

function position(element: HTMLElement, anchors?: string): ReadingPosition {
  const value: ReadingPosition = { top: element.scrollTop, left: element.scrollLeft };
  if (!anchors) return value;
  const viewport = element.getBoundingClientRect();
  const nodes = element.querySelectorAll<HTMLElement>(anchors);
  for (let index = 0; index < nodes.length; index++) {
    const bounds = nodes[index].getBoundingClientRect();
    if (bounds.height && bounds.bottom > viewport.top && bounds.top < viewport.bottom) return { ...value, anchor: index, offset: bounds.top - viewport.top };
  }
  return value;
}

/** Restore after real content acquires its size; a reader's gesture always takes precedence over a pending restore. */
export function useReadingScroll({ viewport, content, state, scope, ready = true, visible = true, anchors }: {
  viewport: RefObject<HTMLElement | null>; content: RefObject<HTMLElement | null>; state?: MaterialReadingState;
  scope: string; ready?: boolean; visible?: boolean; anchors?: string;
}) {
  const local = useRef<Record<string, ReadingPosition>>({}); const positions = state?.positions ?? local.current;
  const session = useRef<{ scope: string; positions: typeof positions; visible: boolean } | null>(null);
  const pending = useRef(false); const [away, setAway] = useState((positions[scope]?.top ?? 0) > 100);
  useLayoutEffect(() => {
    if (session.current?.scope !== scope || session.current.positions !== positions || !session.current.visible && visible) {
      pending.current = !!positions[scope]; setAway((positions[scope]?.top ?? 0) > 100);
      if (!pending.current && viewport.current) { viewport.current.scrollTop = 0; viewport.current.scrollLeft = 0; }
    }
    session.current = { scope, positions, visible };
    if (!visible || !ready) return;
    let active = true;
    function restore() {
      const element = viewport.current; const saved = positions[scope];
      if (!active || !pending.current || !element || !saved || element.closest('[hidden]')) return;
      const node = saved.anchor !== undefined && anchors ? element.querySelectorAll<HTMLElement>(anchors).item(saved.anchor) : null;
      const bounds = node?.getBoundingClientRect();
      const anchored = !!bounds?.height;
      element.scrollTop = anchored ? element.scrollTop + bounds!.top - element.getBoundingClientRect().top - (saved.offset ?? 0) : saved.top;
      element.scrollLeft = saved.left;
      // An image/PDF may still be loading. Do not replace the saved position with a temporarily clamped zero.
      if (anchored || element.scrollHeight - element.clientHeight >= saved.top - 1) {
        pending.current = false; positions[scope] = position(element, anchors);
      }
      setAway(element.scrollTop > 100);
    }
    restore();
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(restore);
    if (viewport.current) observer?.observe(viewport.current);
    if (content.current) observer?.observe(content.current);
    return () => { active = false; observer?.disconnect(); };
  }, [scope, positions, ready, visible, anchors, viewport, content]);
  function remember() {
    const element = viewport.current;
    if (!visible || !ready || pending.current || !element || element.closest('[hidden]')) return;
    positions[scope] = position(element, anchors); setAway(element.scrollTop > 100);
  }
  function interrupt() { pending.current = false; remember(); }
  function start() {
    pending.current = false; positions[scope] = { top: 0, left: 0 };
    if (viewport.current) { viewport.current.scrollTop = 0; viewport.current.scrollLeft = 0; viewport.current.focus({ preventScroll: true }); }
    setAway(false);
  }
  return { away, start, events: {
    onScroll: remember, onWheelCapture: interrupt, onPointerDownCapture: interrupt,
    onFocusCapture: (event: FocusEvent<HTMLElement>) => { if (event.target !== viewport.current) interrupt(); },
    onKeyDownCapture: (event: KeyboardEvent<HTMLElement>) => { if (['Home', 'End', 'PageUp', 'PageDown', 'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', ' '].includes(event.key)) interrupt(); },
  } };
}

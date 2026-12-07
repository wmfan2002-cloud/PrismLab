import { useEffect, useRef, useState } from 'react';
import { useLatest } from './chat/useCommand';
import { visibleControl } from './ui/Modal';
import { isHintDismissal } from './ui/Hint';

function isEditableTarget(target: EventTarget | null): boolean {
  const node = target instanceof Element ? target : document.activeElement;
  if (!node) return false;
  if (node instanceof HTMLElement && node.isContentEditable) return true;
  return !!node.closest('input, textarea, select, [contenteditable=""], [contenteditable="true"], [contenteditable="plaintext-only"]');
}

export function useDrawer(open: boolean, onClose: () => void, query = '(max-width: 760px)') {
  const [narrow, setNarrow] = useState(() => window.matchMedia(query).matches);
  const panel = useRef<HTMLElement>(null); const trigger = useRef<HTMLButtonElement>(null);
  const close = useLatest(onClose);
  useEffect(() => {
    const media = window.matchMedia(query); setNarrow(media.matches);
    const changed = (event: MediaQueryListEvent) => setNarrow(event.matches);
    media.addEventListener('change', changed); return () => media.removeEventListener('change', changed);
  }, [query]);
  useEffect(() => {
    if (!narrow || !open || !panel.current) return;
    const element = panel.current;
    const controls = () => [...element.querySelectorAll<HTMLElement>('button:not(:disabled), a[href], input:not(:disabled), select:not(:disabled), textarea:not(:disabled), summary, [tabindex="0"]')].filter(visibleControl);
    const focused = document.activeElement;
    const alreadyInside = focused instanceof HTMLElement && element.contains(focused) && !focused.matches(':disabled') && visibleControl(focused);
    if (!alreadyInside && !document.querySelector('[role="dialog"][aria-modal="true"]')) (controls()[0] ?? element).focus();
    const key = (event: KeyboardEvent) => {
      if (event.defaultPrevented && !isHintDismissal(event) || event.isComposing || event.keyCode === 229 || element.closest('[hidden], [inert]') || !element.contains(document.activeElement) || document.querySelector('[role="dialog"][aria-modal="true"]')) return;
      if (event.key === 'Escape') {
        if (isEditableTarget(event.target)) return;
        event.preventDefault();
        close.current();
      }
      if (event.key === 'Tab') {
        const items = controls(); const first = items[0]; const last = items.at(-1);
        if (!first) { event.preventDefault(); element.focus(); }
        else if (event.shiftKey && (document.activeElement === first || !element.contains(document.activeElement))) { event.preventDefault(); last?.focus(); }
        else if (!event.shiftKey && (document.activeElement === last || !element.contains(document.activeElement))) { event.preventDefault(); first.focus(); }
      }
    };
    document.addEventListener('keydown', key);
    return () => { document.removeEventListener('keydown', key); if (trigger.current?.isConnected && !trigger.current.closest('[hidden], [inert]') && !document.querySelector('[role="dialog"][aria-modal="true"]')) trigger.current.focus(); };
  }, [narrow, open, close]);
  return { panel, trigger, hidden: narrow && !open, narrow };
}

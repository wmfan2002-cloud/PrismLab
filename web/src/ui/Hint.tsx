import { createContext, useContext, useRef, useState, type ReactElement, type ReactNode } from 'react';
import * as Tooltip from '@radix-ui/react-tooltip';

const Provided = createContext(false);
const dismissedHints = new WeakSet<KeyboardEvent>();

/** Radix prevents the default Escape action; a navigation drawer can still close on this same key. */
export function isHintDismissal(event: KeyboardEvent) { return dismissedHints.has(event); }

/** Share the hover delay across adjacent controls; isolated consumers keep the same defaults. */
export function HintProvider({ children }: { children: ReactNode }) {
  return <Provided.Provider value><Tooltip.Provider delayDuration={500} skipDelayDuration={200}>{children}</Tooltip.Provider></Provided.Provider>;
}

export function Hint({ label, children, side = 'bottom' }: { label: string; children: ReactElement; side?: 'top' | 'right' | 'bottom' | 'left' }) {
  const provided = useContext(Provided);
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  function dismiss(event: KeyboardEvent) {
    const target = event.target instanceof Element ? event.target : null;
    const dialog = trigger.current?.closest('[role="dialog"]');
    const sameDialog = dialog && target?.closest('[role="dialog"]') === dialog;
    if (sameDialog && !target?.matches('input, textarea, select, [contenteditable="true"]')) {
      event.preventDefault(); event.stopPropagation();
    } else dismissedHints.add(event);
    setOpen(false);
  }
  if (!provided) return <HintProvider><Hint label={label} side={side}>{children}</Hint></HintProvider>;
  return <Tooltip.Root open={open} onOpenChange={setOpen}>
    <Tooltip.Trigger ref={trigger} asChild onFocus={event => { if (!event.target.matches(':focus-visible')) event.preventDefault(); }}>{children}</Tooltip.Trigger>
    <Tooltip.Portal><Tooltip.Content className="control-hint" side={side} sideOffset={7} collisionPadding={12} onEscapeKeyDown={dismiss}>{label}</Tooltip.Content></Tooltip.Portal>
  </Tooltip.Root>;
}

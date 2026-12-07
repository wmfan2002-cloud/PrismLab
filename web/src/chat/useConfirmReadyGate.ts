import { useCallback, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from 'react';

/** The short window in which a stray key from whatever opened a high-risk dialog cannot confirm it. */
export const CONFIRM_GUARD_MS = 350;

/**
 * The parts of a key event the gate reads. Native listeners and React handlers accept the same rule, and tests can
 * build the object directly.
 */
export type ConfirmKeyEvent = Pick<ReactKeyboardEvent, 'key' | 'repeat' | 'ctrlKey' | 'metaKey'> & {
  target: EventTarget | null;
  /** Native IME composition flag; a composing key is never a decision. */
  isComposing?: boolean;
  keyCode?: number;
  preventDefault(): void;
  stopPropagation(): void;
};

type GateState = { key: string; armed: boolean; swallowed: boolean };

function isComposingEvent(event: ConfirmKeyEvent) {
  return event.isComposing === true || event.keyCode === 229;
}

function isTyping(event: ConfirmKeyEvent) {
  const target = event.target;
  return target instanceof HTMLElement && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable);
}

/**
 * A text field only takes the Ctrl/Cmd+Enter chord when the caller marked it as the confirm control. An ordinary
 * textarea (the deny reason, for example) keeps that chord for its own editing behaviour.
 */
function isConfirmChordField(target: EventTarget | null) {
  return target instanceof HTMLElement && target.hasAttribute('data-confirm-chord');
}

/** Enter and Space confirm; inside a text field they are ordinary typing unless the field is the confirm control. */
function activation(event: ConfirmKeyEvent): 'Enter' | ' ' | null {
  const key = event.key === 'Spacebar' ? ' ' : event.key;
  if (key !== 'Enter' && key !== ' ') return null;
  if (!isTyping(event)) return key;
  return key === 'Enter' && (event.ctrlKey || event.metaKey) && isConfirmChordField(event.target) ? key : null;
}

/**
 * Guards a high-risk confirmation against the Enter or Space that happened to be down when its dialog appeared.
 * A new `key` disarms the gate for `guardMs`, then a fresh Enter is a real decision again. Held keys never confirm,
 * pointer clicks are never delayed, and no countdown or automatic refusal exists: the only outcome of a stray key is
 * that it does nothing and the user sees why.
 */
export function useConfirmReadyGate(key: string, guardMs = CONFIRM_GUARD_MS) {
  const [gate, setGate] = useState<GateState>(() => ({ key, armed: false, swallowed: false }));
  const swallowedSpaceRef = useRef(false);
  if (gate.key !== key) {
    setGate({ key, armed: false, swallowed: false });
    swallowedSpaceRef.current = false;
  }
  const current = useRef(gate); current.current = gate;
  const surface = useRef<HTMLElement | null>(null);
  useEffect(() => {
    const timer = window.setTimeout(() => setGate(state => state.key === key && !state.armed ? { ...state, armed: true } : state), guardMs);
    return () => window.clearTimeout(timer);
  }, [key, guardMs]);
  const swallow = useCallback((event: ConfirmKeyEvent) => {
    event.preventDefault(); event.stopPropagation();
    setGate(state => state.swallowed ? state : { ...state, swallowed: true });
  }, []);
  /** `true` means the key was swallowed rather than treated as a confirmation. */
  const guardKeyDown = useCallback((event: ConfirmKeyEvent) => {
    if (isComposingEvent(event)) return false;
    const key = activation(event);
    if (!key) return false;
    const swallowIt = !current.current.armed || event.repeat;
    // Space activates a focused button on keyup, after the guard window may already be open. A fresh press also
    // clears a held flag whose keyup never arrived (the window lost focus in between).
    if (key === ' ') swallowedSpaceRef.current = swallowIt;
    if (!swallowIt) return false;
    swallow(event); return true;
  }, [swallow]);
  /**
   * Space activates a button on keyup, so a Space that was down when the dialog opened — or that the gate swallowed
   * during its guard window — must not land as a click.
   */
  const guardKeyUp = useCallback((event: ConfirmKeyEvent) => {
    if (isComposingEvent(event) || activation(event) !== ' ') return false;
    const held = swallowedSpaceRef.current;
    swallowedSpaceRef.current = false;
    if (current.current.armed && !held) return false;
    swallow(event); return true;
  }, [swallow]);
  /** Attach to any element of the dialog; the gate listens in the capture phase of the whole dialog surface. */
  const guardRef = useCallback((node: HTMLElement | null) => { surface.current = node; }, []);
  const resetSwallowed = useCallback(() => setGate(state => state.swallowed ? { ...state, swallowed: false } : state), []);
  useLayoutEffect(() => {
    const found = surface.current?.closest('[role="dialog"]') ?? surface.current;
    const host = found instanceof HTMLElement ? found : null;
    if (!host) return;
    const down = (event: KeyboardEvent) => { guardKeyDown(event); };
    const up = (event: KeyboardEvent) => { guardKeyUp(event); };
    host.addEventListener('keydown', down, true); host.addEventListener('keyup', up, true);
    return () => { host.removeEventListener('keydown', down, true); host.removeEventListener('keyup', up, true); };
  }, [key, guardKeyDown, guardKeyUp]);
  return { armed: gate.armed, swallowed: gate.swallowed, resetSwallowed, guardKeyDown, guardKeyUp, guardRef };
}

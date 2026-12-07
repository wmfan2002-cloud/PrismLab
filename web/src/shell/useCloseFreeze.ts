import { useCallback, useEffect, useRef, useState } from 'react';

export const DEFAULT_CLOSE_FREEZE_MS = 600;

export const CLOSE_FREEZE_WIDTH_STEPS = [
  96, 104, 112, 120, 128, 136, 144, 152, 160, 168, 176, 184, 192, 200, 208, 216, 220,
] as const;

export type CloseFreezeWidthStep = (typeof CLOSE_FREEZE_WIDTH_STEPS)[number];

export function snapCloseFreezeWidth(width: number): CloseFreezeWidthStep {
  if (!Number.isFinite(width) || width <= 0) return 176;
  const clamped = Math.max(CLOSE_FREEZE_WIDTH_STEPS[0], Math.min(CLOSE_FREEZE_WIDTH_STEPS[CLOSE_FREEZE_WIDTH_STEPS.length - 1], width));
  let best: CloseFreezeWidthStep = CLOSE_FREEZE_WIDTH_STEPS[0];
  let bestDelta = Math.abs(clamped - best);
  for (let index = 1; index < CLOSE_FREEZE_WIDTH_STEPS.length; index += 1) {
    const candidate = CLOSE_FREEZE_WIDTH_STEPS[index];
    const delta = Math.abs(clamped - candidate);
    if (delta < bestDelta) {
      best = candidate;
      bestDelta = delta;
    }
  }
  return best;
}

export type UseCloseFreezeResult = {
  closeFrozen: boolean;
  frozenWidthStep: CloseFreezeWidthStep | null;
  freeze: (measuredTabWidth?: number | null) => void;
  unfreezeNow: () => void;
};

/**
 * Chrome / Superset-style anti-misclick tab close freeze hook (strict CSP: zero inline style writes).
 * Holds closed tab widths via discrete data attributes until pointer leaves the strip,
 * keyboard/blur interrupts, or the idle timer expires (`600ms` by default).
 */
export function useCloseFreeze(idleDelayMs = DEFAULT_CLOSE_FREEZE_MS): UseCloseFreezeResult {
  const [closeFrozen, setCloseFrozen] = useState(false);
  const [frozenWidthStep, setFrozenWidthStep] = useState<CloseFreezeWidthStep | null>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const clearTimer = useCallback(() => {
    if (timerRef.current !== null) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  const unfreezeNow = useCallback(() => {
    clearTimer();
    setCloseFrozen(false);
    setFrozenWidthStep(null);
  }, [clearTimer]);

  const freeze = useCallback(
    (measuredTabWidth?: number | null) => {
      clearTimer();
      setCloseFrozen(true);
      if (typeof measuredTabWidth === 'number' && Number.isFinite(measuredTabWidth) && measuredTabWidth > 0) {
        setFrozenWidthStep(current => current ?? snapCloseFreezeWidth(measuredTabWidth));
      }
      timerRef.current = setTimeout(() => {
        timerRef.current = null;
        setCloseFrozen(false);
        setFrozenWidthStep(null);
      }, idleDelayMs);
    },
    [clearTimer, idleDelayMs],
  );

  useEffect(() => {
    if (!closeFrozen) return;
    const handleInterrupt = () => unfreezeNow();
    window.addEventListener('keydown', handleInterrupt);
    window.addEventListener('blur', handleInterrupt);
    return () => {
      window.removeEventListener('keydown', handleInterrupt);
      window.removeEventListener('blur', handleInterrupt);
    };
  }, [closeFrozen, unfreezeNow]);

  useEffect(() => () => clearTimer(), [clearTimer]);

  return {
    closeFrozen,
    frozenWidthStep,
    freeze,
    unfreezeNow,
  };
}

export default useCloseFreeze;

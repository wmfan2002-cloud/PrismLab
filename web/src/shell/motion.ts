/**
 * Shared reduced-motion check and background-rest attribute manager.
 * Sets `data-resting="true"` on `:root` while the document is hidden or unfocused so CSS
 * can pause decorative looping animations without JavaScript timers.
 */
export function motionReduced(): boolean {
  if (typeof document !== 'undefined' && document.documentElement.dataset.reducedMotion === 'true') {
    return true;
  }
  if (typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
    return window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  }
  return false;
}

export function installBackgroundRest(): () => void {
  if (typeof document === 'undefined' || typeof window === 'undefined') {
    return () => undefined;
  }
  const sync = () => {
    const resting = document.visibilityState === 'hidden' || !document.hasFocus();
    if (resting) document.documentElement.dataset.resting = 'true';
    else delete document.documentElement.dataset.resting;
  };
  sync();
  document.addEventListener('visibilitychange', sync);
  window.addEventListener('blur', sync);
  window.addEventListener('focus', sync);
  return () => {
    document.removeEventListener('visibilitychange', sync);
    window.removeEventListener('blur', sync);
    window.removeEventListener('focus', sync);
    delete document.documentElement.dataset.resting;
  };
}

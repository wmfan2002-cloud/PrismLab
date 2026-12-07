import { motionReduced } from './motion';

type ViewTransitionLike = { finished?: Promise<unknown> };
type DocumentWithViewTransition = Document & {
  startViewTransition?: (update: () => void) => ViewTransitionLike;
};

const FALLBACK_CLEANUP_MS = 450;

let activeToken = 0;
let fallbackTimer: number | undefined;

function cleanup(token: number) {
  if (token !== activeToken) return;
  if (fallbackTimer !== undefined) {
    window.clearTimeout(fallbackTimer);
    fallbackTimer = undefined;
  }
  if (typeof document !== 'undefined') {
    delete document.documentElement.dataset.themeTransition;
  }
}

/**
 * Applies a theme mutation inside a View Transition crossfade when supported and allowed.
 * Overlapping rapid toggles supersede earlier cleanups so `data-theme-transition` never sticks.
 */
export function applyThemeWithTransition(apply: () => void, animate: boolean): void {
  const doc = typeof document !== 'undefined' ? (document as DocumentWithViewTransition) : null;
  if (!doc) {
    apply();
    return;
  }
  const token = ++activeToken;
  if (fallbackTimer !== undefined) {
    window.clearTimeout(fallbackTimer);
    fallbackTimer = undefined;
  }
  if (!animate || motionReduced() || doc.visibilityState !== 'visible' || typeof doc.startViewTransition !== 'function') {
    delete doc.documentElement.dataset.themeTransition;
    apply();
    return;
  }
  doc.documentElement.dataset.themeTransition = 'true';
  fallbackTimer = window.setTimeout(() => cleanup(token), FALLBACK_CLEANUP_MS);
  try {
    const transition = doc.startViewTransition(apply);
    void Promise.resolve(transition?.finished).then(
      () => cleanup(token),
      () => cleanup(token),
    );
  } catch {
    apply();
    cleanup(token);
  }
}

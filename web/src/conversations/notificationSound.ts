export type NotificationChimeKind = 'attention' | 'completion';

const BURST_COALESCE_MS = 600;

type AudioGlobal = typeof globalThis & {
  AudioContext?: typeof AudioContext;
  webkitAudioContext?: typeof AudioContext;
};

let sharedContext: AudioContext | null = null;
let lastPlayedAt = 0;
let unlockListenersInstalled = false;

function audioContextCtor(): typeof AudioContext | null {
  if (typeof window === 'undefined') return null;
  const target = window as unknown as AudioGlobal;
  return target.AudioContext ?? target.webkitAudioContext ?? null;
}

function getOrCreateContext(): AudioContext | null {
  const Ctor = audioContextCtor();
  if (!Ctor) return null;
  if (!sharedContext || sharedContext.state === 'closed') {
    sharedContext = new Ctor();
  }
  return sharedContext;
}

function removeUnlockListeners() {
  if (!unlockListenersInstalled || typeof window === 'undefined') return;
  unlockListenersInstalled = false;
  window.removeEventListener('pointerdown', handleUserGesture, true);
  window.removeEventListener('keydown', handleUserGesture, true);
}

function handleUserGesture() {
  try {
    const ctx = getOrCreateContext();
    if (!ctx) {
      removeUnlockListeners();
      return;
    }
    if (ctx.state === 'running') {
      removeUnlockListeners();
      return;
    }
    void ctx.resume().then(() => {
      if (ctx.state === 'running') removeUnlockListeners();
    }).catch(() => undefined);
  } catch {
    removeUnlockListeners();
  }
}

export function unlockNotificationAudio(): void {
  if (typeof window === 'undefined' || unlockListenersInstalled) return;
  if (!audioContextCtor()) return;
  unlockListenersInstalled = true;
  window.addEventListener('pointerdown', handleUserGesture, { capture: true, passive: true });
  window.addEventListener('keydown', handleUserGesture, { capture: true, passive: true });
}

function scheduleTone(
  ctx: AudioContext,
  frequency: number,
  startOffsetSec: number,
  durationSec: number,
  peakGain: number,
) {
  const start = ctx.currentTime + startOffsetSec;
  const attackEnd = start + 0.012;
  const stopAt = start + durationSec;

  const osc = ctx.createOscillator();
  const gain = ctx.createGain();
  osc.type = 'sine';
  osc.frequency.setValueAtTime(frequency, start);

  gain.gain.setValueAtTime(0.0001, start);
  gain.gain.linearRampToValueAtTime(peakGain, attackEnd);
  gain.gain.exponentialRampToValueAtTime(0.0001, stopAt);

  osc.connect(gain);
  gain.connect(ctx.destination);
  osc.start(start);
  osc.stop(stopAt + 0.02);
}

function renderChime(ctx: AudioContext, kind: NotificationChimeKind) {
  if (kind === 'attention') {
    // Gentle ascending fourth (E5 -> A5) with a soft harmonic shimmer for approvals/questions.
    scheduleTone(ctx, 659.25, 0.01, 0.2, 0.075);
    scheduleTone(ctx, 1318.5, 0.01, 0.14, 0.016);
    scheduleTone(ctx, 880.0, 0.125, 0.27, 0.085);
    scheduleTone(ctx, 1760.0, 0.125, 0.18, 0.014);
  } else {
    // Calm resolved fifth (C5 -> G5) for completed tasks or rounds.
    scheduleTone(ctx, 523.25, 0.01, 0.19, 0.07);
    scheduleTone(ctx, 783.99, 0.115, 0.28, 0.075);
  }
}

/**
 * Play a soft synthesized Web Audio chime. Coalesces bursts within 600ms so parallel completions
 * never clip, and fails silently in environments without Web Audio support.
 */
export function playNotificationChime(
  kind: NotificationChimeKind,
  options?: { force?: boolean },
): boolean {
  try {
    const now = Date.now();
    if (!options?.force && now - lastPlayedAt < BURST_COALESCE_MS) {
      return false;
    }
    const ctx = getOrCreateContext();
    if (!ctx) return false;
    lastPlayedAt = now;
    if (ctx.state === 'suspended') {
      void ctx.resume().then(() => {
        try {
          if (ctx.state === 'running') renderChime(ctx, kind);
        } catch { /* ignore audio errors */ }
      }).catch(() => undefined);
      return true;
    }
    renderChime(ctx, kind);
    return true;
  } catch {
    return false;
  }
}

unlockNotificationAudio();

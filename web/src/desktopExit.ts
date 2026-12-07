import { useEffect, useRef } from 'react';
import { getRuntimeConnection, subscribeRuntimeConnection, type DesktopConnectionState } from './runtimeConnection';
import { listenDesktopEvent } from './shell/desktopBridge';

export type DesktopExitRequest = {
  version: 1; requestId: string; serviceId: string; ownership: 'owned' | 'attached'; serviceEnded: boolean;
};
export type DesktopExitRelease = { kind: 'window_only' } | { kind: 'service_finished'; serviceId: string; commandId: string };
export type DesktopExitState = {
  disposition: 'opening' | 'presented' | 'blocked' | 'cancelled' | 'release' | 'unavailable';
  release?: DesktopExitRelease;
};
export type DesktopExitReply = DesktopExitState & { version: 1; requestId: string; bindingId: string };
export type DesktopServiceEnd = { version: 1; serviceId: string };
export type DesktopExitHook = { version: 1; request(input: unknown): DesktopExitReply; status(requestId: unknown): DesktopExitReply; cancel(requestId: unknown): DesktopExitReply; serviceEnded(input: unknown): void };
export type DesktopExitOwner = {
  request(input: DesktopExitRequest, change: 'new' | 'focus' | 'ended'): void;
  status(input: DesktopExitRequest): DesktopExitState;
  cancel?(requestId: string): void;
  serviceEnded?(input: DesktopServiceEnd): void;
};

declare global { interface Window { __PRISMLAB_DESKTOP_EXIT__?: DesktopExitHook; __PRISMLAB_DESKTOP_SERVICE_END__?: unknown } }

const NONCE = /^[a-f0-9]{32}$/;
const IDENTIFIER = /^[A-Za-z0-9_-]{1,128}$/;
const INPUT_KEYS = ['version', 'requestId', 'serviceId', 'ownership', 'serviceEnded'];
const unavailable: DesktopExitState = { disposition: 'unavailable' };
function requestId(value: unknown) { return typeof value === 'string' && NONCE.test(value) ? value : ''; }
function parseServiceEnd(input: unknown): DesktopServiceEnd | null {
  if (!input || typeof input !== 'object' || Array.isArray(input)) return null;
  const value = input as Record<string, unknown>;
  if (Object.keys(value).length !== 2 || value.version !== 1 || typeof value.serviceId !== 'string' || !IDENTIFIER.test(value.serviceId)) return null;
  return Object.freeze({ version: 1, serviceId: value.serviceId });
}
function parse(input: unknown): DesktopExitRequest | null {
  if (!input || typeof input !== 'object' || Array.isArray(input)) return null;
  const value = input as Record<string, unknown>;
  if (Object.keys(value).length !== INPUT_KEYS.length || INPUT_KEYS.some(key => !Object.hasOwn(value, key))) return null;
  if (value.version !== 1 || !requestId(value.requestId) || typeof value.serviceId !== 'string' || !IDENTIFIER.test(value.serviceId)
    || (value.ownership !== 'owned' && value.ownership !== 'attached') || typeof value.serviceEnded !== 'boolean') return null;
  return Object.freeze({ version: 1, requestId: value.requestId as string, serviceId: value.serviceId, ownership: value.ownership, serviceEnded: value.serviceEnded });
}

/** Native evaluates this tiny interface; it grants no IPC, process, file or navigation capability to Web code. */
export function installDesktopExit(owner: DesktopExitOwner): () => void {
  if (window.__PRISMLAB_DESKTOP_EXIT__) return () => undefined;
  const bindingId = crypto.randomUUID().replaceAll('-', '');
  type Entry = { input: DesktopExitRequest; terminal?: DesktopExitState };
  const entries = new Map<string, Entry>(); const cancelled = new Set<string>();
  const blocked: DesktopExitState = { disposition: 'blocked' };
  const saturated = () => entries.size >= 256 || cancelled.size >= 256;
  let current: Entry | undefined; let live = true;
  function reply(id: string, state: DesktopExitState): DesktopExitReply {
    return { version: 1, requestId: id, bindingId, disposition: state.disposition, ...(state.disposition === 'release' && state.release ? { release: { ...state.release } } : {}) };
  }
  function state(entry: Entry): DesktopExitState {
    if (!live) return unavailable;
    if (entry.terminal) return entry.terminal;
    try {
      const next = owner.status(entry.input);
      // Cancellation survives late native end notifications and later requests in this document.
      if (next.disposition === 'cancelled' || next.disposition === 'unavailable') entry.terminal = { disposition: next.disposition };
      if (next.disposition === 'release') {
        const release = next.release;
        if (!release || !['window_only', 'service_finished'].includes(release.kind)
          || (release.kind === 'window_only' && entry.input.ownership !== 'attached' && !entry.input.serviceEnded)
          || (release.kind === 'service_finished' && (release.serviceId !== entry.input.serviceId || typeof release.commandId !== 'string' || !IDENTIFIER.test(release.commandId)))) return unavailable;
      }
      return next;
    } catch { entry.terminal = unavailable; return unavailable; }
  }
  function cancel(id: string): DesktopExitReply {
    if (!id || !live) return reply(id, unavailable);
    const entry = entries.get(id);
    if (entry) {
      const notify = entry === current && entry.terminal?.disposition !== 'cancelled';
      entry.terminal = { disposition: 'cancelled' };
      if (notify) { try { owner.cancel?.(id); } catch { /* Revocation never grants a release. */ } }
    } else if (cancelled.size < 256) {
      // Cancellation can arrive before a queued native request is evaluated.
      cancelled.add(id);
    }
    return reply(id, { disposition: 'cancelled' });
  }
  const hook: DesktopExitHook = Object.freeze({
    version: 1,
    request(input: unknown) {
      let next: DesktopExitRequest | null;
      try { next = parse(input); } catch { next = null; }
      if (!next || !live) return reply(next?.requestId ?? '', unavailable);
      if (cancelled.has(next.requestId)) return reply(next.requestId, { disposition: 'cancelled' });
      const previous = entries.get(next.requestId);
      if (previous) {
        if (previous.input.serviceId !== next.serviceId || previous.input.ownership !== next.ownership || (previous.input.serviceEnded && !next.serviceEnded)) return reply(next.requestId, unavailable);
        const before = state(previous);
        if (before.disposition === 'cancelled' || before.disposition === 'unavailable') return reply(next.requestId, before);
        const change = !previous.input.serviceEnded && next.serviceEnded ? 'ended' : 'focus';
        previous.input = next;
        try { owner.request(next, change); } catch { previous.terminal = unavailable; }
        return reply(next.requestId, state(previous));
      }
      // Never turn a responsive refusal or bounded nonce capacity into native
      // unavailable fallback. A fresh same-context attempt may retire an orphan
      // presentation, but not its HTTP operation, work blockers or old permission.
      if (saturated()) return reply(next.requestId, blocked);
      if (current && !['cancelled', 'unavailable'].includes(state(current).disposition)) {
        if (current.input.serviceId !== next.serviceId || current.input.ownership !== next.ownership || (current.input.serviceEnded && !next.serviceEnded)) return reply(next.requestId, blocked);
        cancel(current.input.requestId);
      }
      current = { input: next }; entries.set(next.requestId, current);
      try { owner.request(next, 'new'); } catch { current.terminal = unavailable; return reply(next.requestId, unavailable); }
      // Rendering and user decisions happen later. Receiving X can never synchronously release a window.
      return reply(next.requestId, { disposition: 'opening' });
    },
    status(value: unknown) {
      const id = requestId(value); const entry = entries.get(id);
      if (!live || !id) return reply(id, unavailable);
      if (cancelled.has(id)) return reply(id, { disposition: 'cancelled' });
      return reply(id, entry ? state(entry) : saturated() || (current && !current.terminal) ? blocked : unavailable);
    },
    cancel(value: unknown) { return cancel(requestId(value)); },
    serviceEnded(value: unknown) {
      if (!live) return;
      let input: DesktopServiceEnd | null;
      try { input = parseServiceEnd(value); } catch { return; }
      if (input) owner.serviceEnded?.(input);
    },
  });
  let lastEndedServiceId: string | null = null;
  function notifyDesktopConnectionEnd(state: DesktopConnectionState | null, fallbackServiceId: string | null) {
    if (!live || !state) return;
    if (state.state === 'connected') {
      if (lastEndedServiceId && state.serviceId !== lastEndedServiceId) {
        lastEndedServiceId = null;
      }
      return;
    }
    if (state.state !== 'ended') return;
    const endedId = state.serviceId ?? fallbackServiceId;
    if (!endedId || endedId === lastEndedServiceId) return;
    const parsed = parseServiceEnd({ version: 1, serviceId: endedId });
    if (!parsed) return;
    lastEndedServiceId = parsed.serviceId;
    owner.serviceEnded?.(parsed);
  }
  const unsubscribeRuntime = subscribeRuntimeConnection(() => {
    const conn = getRuntimeConnection();
    notifyDesktopConnectionEnd(conn.desktopState, conn.serviceId);
  });
  const unsubscribeDesktopEvent = listenDesktopEvent('desktop:connection', payload => {
    notifyDesktopConnectionEnd(payload, getRuntimeConnection().serviceId);
  });

  Object.defineProperty(window, '__PRISMLAB_DESKTOP_EXIT__', { configurable: true, value: hook });
  hook.serviceEnded(window.__PRISMLAB_DESKTOP_SERVICE_END__);
  const initialConn = getRuntimeConnection();
  notifyDesktopConnectionEnd(initialConn.desktopState, initialConn.serviceId);
  return () => {
    live = false; entries.clear(); cancelled.clear(); current = undefined;
    unsubscribeRuntime();
    unsubscribeDesktopEvent();
    if (window.__PRISMLAB_DESKTOP_EXIT__ === hook) delete window.__PRISMLAB_DESKTOP_EXIT__;
  };
}

/** Exactly one actual lifecycle owner installs the hook; StrictMode cleanup invalidates the old binding. */
export function useDesktopExit(owner: DesktopExitOwner) {
  const latest = useRef(owner); latest.current = owner;
  useEffect(() => installDesktopExit({ request: (input, change) => latest.current.request(input, change), status: input => latest.current.status(input), cancel: id => latest.current.cancel?.(id), serviceEnded: input => latest.current.serviceEnded?.(input) }), []);
}

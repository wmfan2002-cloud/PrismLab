import { useSyncExternalStore } from 'react';

export type DesktopConnectionMode = 'owned' | 'existing' | 'existing_unverified';

export type DesktopConnectionState =
  | { state: 'connecting'; title: string; message: string }
  | { state: 'recovering'; previousServiceId?: string; title: string; message: string }
  | { state: 'connected'; apiOrigin: string; token: string; serviceId: string; mode: DesktopConnectionMode }
  | {
      state: 'installation_check';
      promptId: string;
      title: string;
      message: string;
      matched: 'different' | 'unverified';
      version?: string;
    }
  | { state: 'ended'; serviceId?: string; code?: string; title: string; message: string }
  | { state: 'error'; title: string; message: string };

export interface RuntimeConnectionSnapshot {
  mode: 'browser' | 'desktop';
  apiOrigin: string;
  token: string;
  serviceId: string | null;
  desktopState: DesktopConnectionState | null;
}

const SANDBOX_HTML_PATH_RE = /^\/sandbox\/html\/[A-Za-z0-9_-]+$/;
const SESSION_TOKEN_KEY = 'prismlab.connection-token';

function detectTauriInternals(): boolean {
  if (typeof window === 'undefined') return false;
  const candidate = (window as unknown as { __TAURI_INTERNALS__?: { invoke?: unknown } }).__TAURI_INTERNALS__;
  return typeof candidate?.invoke === 'function';
}

function normalizeOrigin(raw: string | undefined | null): string {
  if (typeof raw !== 'string') return '';
  return raw.trim().replace(/\/+$/, '');
}

function readInitialBrowserToken(): string {
  if (typeof window === 'undefined' || detectTauriInternals()) return '';
  try {
    return window.sessionStorage.getItem(SESSION_TOKEN_KEY) ?? '';
  } catch {
    return '';
  }
}

function createInitialSnapshot(): RuntimeConnectionSnapshot {
  const desktop = detectTauriInternals();
  return Object.freeze({
    mode: desktop ? 'desktop' : 'browser',
    apiOrigin: '',
    token: desktop ? '' : readInitialBrowserToken(),
    serviceId: null,
    desktopState: null,
  });
}

let snapshot: RuntimeConnectionSnapshot = createInitialSnapshot();
const listeners = new Set<() => void>();

function desktopStateEqual(
  left: DesktopConnectionState | null,
  right: DesktopConnectionState | null,
): boolean {
  if (left === right) return true;
  if (!left || !right || left.state !== right.state) return false;
  switch (left.state) {
    case 'connecting':
    case 'error':
      return left.title === (right as typeof left).title && left.message === (right as typeof left).message;
    case 'recovering': {
      const r = right as typeof left;
      return left.title === r.title && left.message === r.message && left.previousServiceId === r.previousServiceId;
    }
    case 'connected': {
      const r = right as typeof left;
      return (
        left.apiOrigin === r.apiOrigin
        && left.token === r.token
        && left.serviceId === r.serviceId
        && left.mode === r.mode
      );
    }
    case 'installation_check': {
      const r = right as typeof left;
      return (
        left.promptId === r.promptId
        && left.title === r.title
        && left.message === r.message
        && left.matched === r.matched
        && left.version === r.version
      );
    }
    case 'ended': {
      const r = right as typeof left;
      return (
        left.serviceId === r.serviceId
        && left.code === r.code
        && left.title === r.title
        && left.message === r.message
      );
    }
  }
}

function snapshotsEqual(left: RuntimeConnectionSnapshot, right: RuntimeConnectionSnapshot): boolean {
  return (
    left.mode === right.mode
    && left.apiOrigin === right.apiOrigin
    && left.token === right.token
    && left.serviceId === right.serviceId
    && desktopStateEqual(left.desktopState, right.desktopState)
  );
}

function emit(): void {
  for (const listener of listeners) {
    listener();
  }
}

export function getRuntimeConnection(): RuntimeConnectionSnapshot {
  return snapshot;
}

export function setRuntimeConnection(next: Partial<RuntimeConnectionSnapshot>): void {
  const mode = next.mode ?? snapshot.mode;
  const apiOrigin = next.apiOrigin !== undefined ? normalizeOrigin(next.apiOrigin) : snapshot.apiOrigin;
  const token = next.token !== undefined ? next.token : snapshot.token;
  const serviceId = next.serviceId !== undefined ? next.serviceId : snapshot.serviceId;
  const desktopState = next.desktopState !== undefined ? next.desktopState : snapshot.desktopState;
  const candidate: RuntimeConnectionSnapshot = Object.freeze({
    mode,
    apiOrigin: mode === 'browser' && next.apiOrigin === undefined ? '' : apiOrigin,
    token,
    serviceId,
    desktopState,
  });
  if (snapshotsEqual(snapshot, candidate)) return;
  snapshot = candidate;
  emit();
}

export function applyDesktopConnectionState(state: DesktopConnectionState): void {
  switch (state.state) {
    case 'connected': {
      const normalizedOrigin = normalizeOrigin(state.apiOrigin);
      const normalizedState: DesktopConnectionState = {
        ...state,
        apiOrigin: normalizedOrigin,
      };
      setRuntimeConnection({
        mode: 'desktop',
        apiOrigin: normalizedOrigin,
        token: state.token,
        serviceId: state.serviceId,
        desktopState: normalizedState,
      });
      return;
    }
    case 'recovering': {
      setRuntimeConnection({
        mode: 'desktop',
        serviceId: state.previousServiceId ?? snapshot.serviceId,
        desktopState: state,
      });
      return;
    }
    case 'ended': {
      setRuntimeConnection({
        mode: 'desktop',
        serviceId: state.serviceId ?? snapshot.serviceId,
        desktopState: state,
      });
      return;
    }
    case 'connecting':
    case 'installation_check':
    case 'error': {
      setRuntimeConnection({
        mode: 'desktop',
        desktopState: state,
      });
      return;
    }
  }
}

export function subscribeRuntimeConnection(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useRuntimeConnection(): RuntimeConnectionSnapshot {
  return useSyncExternalStore(
    subscribeRuntimeConnection,
    getRuntimeConnection,
    getRuntimeConnection,
  );
}

export function resolveApiUrl(path: string, apiOriginOverride?: string): string {
  const rawOrigin = apiOriginOverride !== undefined ? apiOriginOverride : snapshot.apiOrigin;
  const origin = normalizeOrigin(rawOrigin);
  if (!origin) return path;
  return `${origin}${path.startsWith('/') ? path : `/${path}`}`;
}

export function resolveSandboxUrl(path: string, apiOriginOverride?: string): string | null {
  if (typeof path !== 'string' || !SANDBOX_HTML_PATH_RE.test(path)) return null;
  const rawOrigin = apiOriginOverride !== undefined ? apiOriginOverride : snapshot.apiOrigin;
  const trimmedOrigin = normalizeOrigin(rawOrigin);
  const windowOrigin =
    typeof window !== 'undefined' && typeof window.location?.origin === 'string' && window.location.origin !== 'null'
      ? normalizeOrigin(window.location.origin)
      : '';
  const expectedOrigin = trimmedOrigin || windowOrigin;
  if (!expectedOrigin) return null;

  try {
    const base = new URL(expectedOrigin);
    if ((base.protocol !== 'http:' && base.protocol !== 'https:') || base.origin === 'null') {
      return null;
    }
    if (base.origin !== expectedOrigin) return null;
    const parsed = new URL(path, base.origin);
    if (
      parsed.origin !== base.origin
      || parsed.pathname !== path
      || parsed.search !== ''
      || parsed.hash !== ''
      || parsed.username !== ''
      || parsed.password !== ''
    ) {
      return null;
    }
    return parsed.href;
  } catch {
    return null;
  }
}

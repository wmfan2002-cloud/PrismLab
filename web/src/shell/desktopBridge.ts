import {
  applyDesktopConnectionState,
  type DesktopConnectionState,
} from '../runtimeConnection';

export type DesktopPlatform = 'windows' | 'macos' | 'linux';
export type DesktopThemePreference = 'system' | 'light' | 'dark';
export type DesktopResolvedTheme = 'light' | 'dark';
export type DesktopKeepAwakeMode = 'off' | 'auto' | 'on';
export type DesktopCloseBehavior = 'ask' | 'tray' | 'quit';
export type DesktopCloseAction = 'tray' | 'quit' | 'cancel';
export type DesktopCloseOwnership = 'owned' | 'attached';
export type DesktopNotificationCategory = 'attention' | 'failures' | 'completion';

export interface DesktopCapabilities {
  titlebar: boolean;
  tray: boolean;
  pin: boolean;
  keepAwake: boolean;
  zoom: boolean;
  drop: boolean;
  notices: boolean;
  close: boolean;
  snapLayouts: boolean;
  pickers: boolean;
}

export interface DesktopWindowPrefs {
  alwaysOnTop: boolean;
  keepAwake: DesktopKeepAwakeMode;
  closeBehavior: DesktopCloseBehavior;
  revision: number;
}

export interface DesktopBootstrapState {
  capabilities: DesktopCapabilities;
  platform: DesktopPlatform;
  version: string;
  smoke: boolean;
  connection: DesktopConnectionState;
  closeBehavior: {
    behavior: DesktopCloseBehavior;
    revision: number;
  };
  appearance: {
    preference: DesktopThemePreference;
    resolved: DesktopResolvedTheme;
    zoom: number;
  };
  maximized: boolean;
  alwaysOnTop: boolean;
  keepAwake: DesktopKeepAwakeMode;
}

export interface DesktopPrefsChangedPayload {
  alwaysOnTop?: boolean;
  keepAwake?: DesktopKeepAwakeMode;
  closeBehavior?: DesktopCloseBehavior;
  revision?: number;
}

export interface DesktopWindowStatePayload {
  maximized?: boolean;
  focused?: boolean;
}

export interface DesktopSnapMaximizeStatePayload {
  hovered: boolean;
  pressed: boolean;
}

export interface DesktopCloseRequestedPayload {
  requestId: string;
  ownership: DesktopCloseOwnership;
  activeAgents?: number;
  trayAvailable?: boolean;
}

export interface DesktopCloseCancelledPayload {
  requestId?: string;
}

export interface DesktopNotificationActivatedPayload {
  projectId: string;
  conversationId: string;
  category: DesktopNotificationCategory;
  taskId?: string;
}

export type DesktopDropHoverPayload =
  | { active: true; kind: 'folder' | 'files'; count: number }
  | { active: false };

export type DesktopDropFolderPayload = { path: string } | string;

export interface DesktopDropFilesPayload {
  workspaceFiles: string[];
  uploaded: string[];
  errors: { name: string; message: string }[];
}

export interface DesktopEventMap {
  'desktop:connection': DesktopConnectionState;
  'desktop:prefs-changed': DesktopPrefsChangedPayload;
  'desktop:window-state': DesktopWindowStatePayload;
  'desktop:snap-maximize-state': DesktopSnapMaximizeStatePayload;
  'desktop:close-requested': DesktopCloseRequestedPayload;
  'desktop:close-cancelled': DesktopCloseCancelledPayload;
  'desktop:notification-activated': DesktopNotificationActivatedPayload;
  'desktop:drop-hover': DesktopDropHoverPayload;
  'desktop:drop-folder': DesktopDropFolderPayload;
  'desktop:drop-files': DesktopDropFilesPayload;
}

export type DesktopWindowControlAction =
  | 'minimize'
  | 'toggleMaximize'
  | 'close'
  | 'startDragging'
  | 'isMaximized'
  | 'startResizeDragging';

export interface DesktopDropContextPayload {
  projectId: string;
  workspace: string;
  canAttachFiles: boolean;
}

export interface DesktopSnapMaximizeRectPayload {
  enabled: boolean;
  rect: { x: number; y: number; width: number; height: number } | null;
  viewportWidth: number;
  viewportHeight: number;
  scale: number;
}

interface TauriInternals {
  invoke: <T = unknown>(cmd: string, args?: Record<string, unknown>, options?: unknown) => Promise<T>;
  transformCallback?: (callback: (data: unknown) => void, once?: boolean) => number;
  unregisterCallback?: (id: number) => void;
}

interface TauriEventPluginInternals {
  unregisterListener?: (event: string, eventId: number) => void;
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: TauriInternals;
    __TAURI_EVENT_PLUGIN_INTERNALS__?: TauriEventPluginInternals;
  }
}

const DEFAULT_CAPABILITIES: DesktopCapabilities = Object.freeze({
  titlebar: false,
  tray: false,
  pin: false,
  keepAwake: false,
  zoom: false,
  drop: false,
  notices: false,
  close: false,
  snapLayouts: false,
  pickers: false,
});

const UNSET = Symbol('unset');

interface NativeListenerEntry {
  handlerId: number;
  eventId?: number;
  disposed: boolean;
}

let capabilities: DesktopCapabilities = DEFAULT_CAPABILITIES;
const capabilityListeners = new Set<() => void>();
const eventListeners = new Map<keyof DesktopEventMap, Set<(payload: unknown) => void>>();
const nativeListeners = new Map<keyof DesktopEventMap, NativeListenerEntry>();

let bootstrapInFlight: Promise<DesktopBootstrapState | null> | null = null;
let coreListenersInstalled = false;
let coreCleanups: (() => void)[] = [];
let connectionEventSeq = 0;
let prefsEventSeq = 0;
let windowStateEventSeq = 0;
let cachedMaximized = false;
let cachedSnapMaximizeState: DesktopSnapMaximizeStatePayload = { hovered: false, pressed: false };

let lastAppearanceKey: string | null = null;
let lastMetricsKey: string | null = null;
let lastDropContextKey: string | typeof UNSET = UNSET;
let lastSnapRectKey: string | null = null;

function getTauriInternals(): TauriInternals | null {
  if (typeof window === 'undefined') return null;
  const candidate = window.__TAURI_INTERNALS__;
  if (!candidate || typeof candidate.invoke !== 'function') return null;
  return candidate;
}

export function isTauriDesktop(): boolean {
  return getTauriInternals() !== null;
}

function normalizeCapabilities(raw: Partial<DesktopCapabilities> | null | undefined): DesktopCapabilities {
  return Object.freeze({
    titlebar: raw?.titlebar === true,
    tray: raw?.tray === true,
    pin: raw?.pin === true,
    keepAwake: raw?.keepAwake === true,
    zoom: raw?.zoom === true,
    drop: raw?.drop === true,
    notices: raw?.notices === true,
    close: raw?.close === true,
    snapLayouts: raw?.snapLayouts === true,
    pickers: raw?.pickers === true,
  });
}

function capabilitiesEqual(left: DesktopCapabilities, right: DesktopCapabilities): boolean {
  return (
    left.titlebar === right.titlebar
    && left.tray === right.tray
    && left.pin === right.pin
    && left.keepAwake === right.keepAwake
    && left.zoom === right.zoom
    && left.drop === right.drop
    && left.notices === right.notices
    && left.close === right.close
    && left.snapLayouts === right.snapLayouts
    && left.pickers === right.pickers
  );
}

function updateCapabilities(next: DesktopCapabilities): void {
  if (capabilitiesEqual(capabilities, next)) return;
  capabilities = next;
  for (const listener of capabilityListeners) {
    listener();
  }
  if (typeof window !== 'undefined') {
    const events = [
      'prismlab:desktop-titlebar-ready',
      'prismlab:desktop-tray-ready',
      'prismlab:desktop-pin-ready',
      'prismlab:desktop-awake-ready',
      'prismlab:desktop-zoom-ready',
      'prismlab:desktop-drop-ready',
      'prismlab:desktop-notices-ready',
    ];
    for (const name of events) {
      window.dispatchEvent(new Event(name));
    }
  }
}

export function getDesktopCapabilities(): DesktopCapabilities {
  return capabilities;
}

export function subscribeDesktopCapabilities(listener: () => void): () => void {
  capabilityListeners.add(listener);
  return () => {
    capabilityListeners.delete(listener);
  };
}

export function getDesktopMaximizedState(): boolean {
  return cachedMaximized;
}

export function getDesktopSnapMaximizeState(): DesktopSnapMaximizeStatePayload {
  return cachedSnapMaximizeState;
}

function dispatchLocalEvent<K extends keyof DesktopEventMap>(event: K, payload: DesktopEventMap[K]): void {
  const listeners = eventListeners.get(event);
  if (!listeners || listeners.size === 0) return;
  for (const listener of [...listeners]) {
    try {
      listener(payload);
    } catch {
      /* Isolate individual listener errors so other subscribers still receive desktop events. */
    }
  }
}

function cleanupNativeListener(event: keyof DesktopEventMap, eventId: number | undefined, handlerId: number): void {
  const internals = getTauriInternals();
  if (typeof window !== 'undefined' && eventId !== undefined) {
    try {
      window.__TAURI_EVENT_PLUGIN_INTERNALS__?.unregisterListener?.(event, eventId);
    } catch {
      /* Ignore plugin unregister errors during teardown. */
    }
  }
  if (internals && handlerId >= 0) {
    try {
      internals.unregisterCallback?.(handlerId);
    } catch {
      /* Ignore callback unregister errors. */
    }
  }
  if (internals && eventId !== undefined) {
    void internals.invoke('plugin:event|unlisten', { event, eventId }).catch(() => undefined);
  }
}

function ensureNativeListener(event: keyof DesktopEventMap): void {
  if (nativeListeners.has(event)) return;
  const internals = getTauriInternals();
  if (!internals || typeof internals.transformCallback !== 'function') return;

  const entry: NativeListenerEntry = {
    handlerId: -1,
    disposed: false,
  };
  const handlerId = internals.transformCallback((rawEvent: unknown) => {
    if (entry.disposed) return;
    const payload =
      rawEvent && typeof rawEvent === 'object' && 'payload' in rawEvent
        ? (rawEvent as { payload: unknown }).payload
        : rawEvent;
    dispatchLocalEvent(event, payload as DesktopEventMap[typeof event]);
  });
  entry.handlerId = handlerId;
  nativeListeners.set(event, entry);

  void internals
    .invoke<number>('plugin:event|listen', {
      event,
      target: { kind: 'Any' },
      handler: handlerId,
    })
    .then(eventId => {
      if (entry.disposed) {
        cleanupNativeListener(event, eventId, handlerId);
      } else {
        entry.eventId = eventId;
      }
    })
    .catch(() => {
      if (nativeListeners.get(event) === entry) {
        nativeListeners.delete(event);
      }
      try {
        internals.unregisterCallback?.(handlerId);
      } catch {
        /* Ignore callback cleanup failures. */
      }
    });
}

function releaseNativeListener(event: keyof DesktopEventMap): void {
  const entry = nativeListeners.get(event);
  if (!entry) return;
  entry.disposed = true;
  nativeListeners.delete(event);
  cleanupNativeListener(event, entry.eventId, entry.handlerId);
}

export function listenDesktopEvent<K extends keyof DesktopEventMap>(
  event: K,
  handler: (payload: DesktopEventMap[K]) => void,
): () => void {
  let set = eventListeners.get(event);
  if (!set) {
    set = new Set();
    eventListeners.set(event, set);
  }
  const wrapped = handler as (payload: unknown) => void;
  set.add(wrapped);
  if (isTauriDesktop()) {
    ensureNativeListener(event);
  }
  return () => {
    const current = eventListeners.get(event);
    if (!current) return;
    current.delete(wrapped);
    if (current.size === 0) {
      eventListeners.delete(event);
      releaseNativeListener(event);
    }
  };
}

function installCoreListeners(): void {
  if (coreListenersInstalled || !isTauriDesktop()) return;
  coreListenersInstalled = true;

  const coreEvents: readonly (keyof DesktopEventMap)[] = [
    'desktop:connection',
    'desktop:prefs-changed',
    'desktop:window-state',
    'desktop:snap-maximize-state',
    'desktop:close-requested',
    'desktop:close-cancelled',
    'desktop:notification-activated',
    'desktop:drop-hover',
    'desktop:drop-folder',
    'desktop:drop-files',
  ];

  for (const eventName of coreEvents) {
    ensureNativeListener(eventName);
  }

  coreCleanups.push(
    listenDesktopEvent('desktop:connection', payload => {
      if (!payload || typeof payload !== 'object' || typeof payload.state !== 'string') return;
      connectionEventSeq += 1;
      applyDesktopConnectionState(payload);
    }),
    listenDesktopEvent('desktop:prefs-changed', () => {
      prefsEventSeq += 1;
    }),
    listenDesktopEvent('desktop:window-state', payload => {
      windowStateEventSeq += 1;
      if (typeof payload?.maximized === 'boolean') {
        cachedMaximized = payload.maximized;
        if (typeof window !== 'undefined') {
          window.__PRISMLAB_WINDOW_MAXIMIZED__ = payload.maximized;
        }
      }
    }),
    listenDesktopEvent('desktop:snap-maximize-state', payload => {
      const next: DesktopSnapMaximizeStatePayload = {
        hovered: payload?.hovered === true,
        pressed: payload?.pressed === true,
      };
      cachedSnapMaximizeState = next;
      if (typeof window !== 'undefined') {
        window.__PRISMLAB_SNAP_MAXIMIZE_STATE__ = next;
      }
    }),
  );
}

export async function bootstrapDesktop(): Promise<DesktopBootstrapState | null> {
  const internals = getTauriInternals();
  if (!internals) return null;
  if (bootstrapInFlight) return bootstrapInFlight;

  installCoreListeners();
  const connSeqBefore = connectionEventSeq;
  const prefsSeqBefore = prefsEventSeq;
  const windowSeqBefore = windowStateEventSeq;

  const request = internals
    .invoke<DesktopBootstrapState>('desktop_bootstrap_state', {})
    .then(raw => {
      const normalizedCaps = normalizeCapabilities(raw?.capabilities);
      updateCapabilities(normalizedCaps);

      if (raw?.connection && connectionEventSeq === connSeqBefore) {
        applyDesktopConnectionState(raw.connection);
      }

      if (windowStateEventSeq === windowSeqBefore && typeof raw?.maximized === 'boolean') {
        cachedMaximized = raw.maximized;
        if (typeof window !== 'undefined') {
          window.__PRISMLAB_WINDOW_MAXIMIZED__ = raw.maximized;
        }
        dispatchLocalEvent('desktop:window-state', { maximized: raw.maximized });
      }

      if (prefsEventSeq === prefsSeqBefore) {
        const initialPrefs: DesktopPrefsChangedPayload = {};
        if (raw?.alwaysOnTop === true) initialPrefs.alwaysOnTop = true;
        if (raw?.keepAwake === 'auto' || raw?.keepAwake === 'on') {
          initialPrefs.keepAwake = raw.keepAwake;
        }
        if (
          raw?.closeBehavior?.behavior === 'ask'
          || raw?.closeBehavior?.behavior === 'tray'
          || raw?.closeBehavior?.behavior === 'quit'
        ) {
          initialPrefs.closeBehavior = raw.closeBehavior.behavior;
          if (typeof raw.closeBehavior.revision === 'number') {
            initialPrefs.revision = raw.closeBehavior.revision;
          }
        }
        if (Object.keys(initialPrefs).length > 0) {
          dispatchLocalEvent('desktop:prefs-changed', initialPrefs);
        }
      }

      return {
        ...raw,
        capabilities: normalizedCaps,
      };
    })
    .finally(() => {
      if (bootstrapInFlight === request) {
        bootstrapInFlight = null;
      }
    });

  bootstrapInFlight = request;
  return request;
}

export async function notifyDesktopAppReady(payload: {
  theme: DesktopResolvedTheme;
  themePreference: DesktopThemePreference;
  uiZoom: number;
  smokeDomReady?: boolean;
}): Promise<void> {
  const internals = getTauriInternals();
  if (!internals) return;
  await internals.invoke<void>('desktop_app_ready', {
    theme: payload.theme,
    themePreference: payload.themePreference,
    uiZoom: payload.uiZoom,
    smokeDomReady: payload.smokeDomReady ?? false,
  });
}

export async function chooseExistingService(promptId: string, useExisting: boolean): Promise<void> {
  const internals = getTauriInternals();
  if (!internals) throw new Error('desktop_only');
  await internals.invoke<void>('desktop_choose_existing_service', {
    promptId,
    useExisting,
  });
}

export function syncDesktopAppearance(payload: {
  preference: DesktopThemePreference;
  resolved: DesktopResolvedTheme;
  uiZoom: number;
}): void {
  const internals = getTauriInternals();
  if (!internals) return;
  const key = `${payload.preference}|${payload.resolved}|${payload.uiZoom}`;
  if (key === lastAppearanceKey) return;
  lastAppearanceKey = key;
  void internals
    .invoke<void>('desktop_set_appearance', {
      preference: payload.preference,
      resolved: payload.resolved,
      uiZoom: payload.uiZoom,
    })
    .catch(() => {
      if (lastAppearanceKey === key) lastAppearanceKey = null;
    });
}

export function syncDesktopShellMetrics(payload: {
  activeAgents: number;
  attentionCount: number;
  attentionUrgent: boolean;
  attentionFailures: number;
}): void {
  const internals = getTauriInternals();
  if (!internals) return;
  const key = `${payload.activeAgents}|${payload.attentionCount}|${payload.attentionUrgent ? 1 : 0}|${payload.attentionFailures}`;
  if (key === lastMetricsKey) return;
  lastMetricsKey = key;
  void internals
    .invoke<void>('desktop_set_shell_metrics', {
      activeAgents: payload.activeAgents,
      attentionCount: payload.attentionCount,
      attentionUrgent: payload.attentionUrgent,
      attentionFailures: payload.attentionFailures,
    })
    .catch(() => {
      if (lastMetricsKey === key) lastMetricsKey = null;
    });
}

export async function syncDesktopWindowPrefs(payload: {
  alwaysOnTop?: boolean;
  keepAwake?: DesktopKeepAwakeMode;
  closeBehavior?: DesktopCloseBehavior;
}): Promise<DesktopWindowPrefs | null> {
  const internals = getTauriInternals();
  if (!internals) return null;
  const args: Record<string, unknown> = {};
  if (payload.alwaysOnTop !== undefined) args.alwaysOnTop = payload.alwaysOnTop;
  if (payload.keepAwake !== undefined) args.keepAwake = payload.keepAwake;
  if (payload.closeBehavior !== undefined) args.closeBehavior = payload.closeBehavior;
  try {
    return await internals.invoke<DesktopWindowPrefs>('desktop_set_window_prefs', args);
  } catch {
    return null;
  }
}

export async function sendDesktopNotification(payload: {
  id: string;
  body: string;
  projectId: string;
  conversationId: string;
  category: DesktopNotificationCategory;
  taskId?: string;
}): Promise<boolean> {
  const internals = getTauriInternals();
  if (!internals) return false;
  try {
    const result = await internals.invoke<{ accepted?: boolean } | boolean>('desktop_send_notification', {
      id: payload.id,
      body: payload.body,
      projectId: payload.projectId,
      conversationId: payload.conversationId,
      category: payload.category,
      ...(payload.taskId !== undefined ? { taskId: payload.taskId } : {}),
    });
    return typeof result === 'boolean' ? result : result?.accepted === true;
  } catch {
    return false;
  }
}

export async function ackDesktopClose(requestId: string): Promise<void> {
  const internals = getTauriInternals();
  if (!internals) return;
  await internals.invoke<void>('desktop_ack_close', { requestId });
}

export async function respondDesktopClose(payload: {
  requestId: string;
  action: DesktopCloseAction;
  remember: boolean;
}): Promise<void> {
  const internals = getTauriInternals();
  if (!internals) return;
  await internals.invoke<void>('desktop_respond_close', {
    requestId: payload.requestId,
    action: payload.action,
    remember: payload.remember,
  });
}

export function setDesktopDropContext(context: DesktopDropContextPayload | null): void {
  const internals = getTauriInternals();
  if (!internals) return;
  const key = context
    ? `${context.projectId}\u0000${context.workspace}\u0000${context.canAttachFiles ? 1 : 0}`
    : 'null';
  if (key === lastDropContextKey) return;
  lastDropContextKey = key;
  void internals
    .invoke<void>('desktop_set_drop_context', { context })
    .catch(() => {
      if (lastDropContextKey === key) lastDropContextKey = UNSET;
    });
}

export function setDesktopSnapMaximizeRect(payload: DesktopSnapMaximizeRectPayload): void {
  const internals = getTauriInternals();
  if (!internals) return;
  const r = payload.rect;
  const key = `${payload.enabled ? 1 : 0}|${r ? `${r.x},${r.y},${r.width},${r.height}` : 'null'}|${payload.viewportWidth},${payload.viewportHeight},${payload.scale}`;
  if (key === lastSnapRectKey) return;
  lastSnapRectKey = key;
  void internals
    .invoke<void>('desktop_set_snap_maximize_rect', {
      enabled: payload.enabled,
      rect: payload.rect,
      viewportWidth: payload.viewportWidth,
      viewportHeight: payload.viewportHeight,
      scale: payload.scale,
    })
    .catch(() => {
      if (lastSnapRectKey === key) lastSnapRectKey = null;
    });
}

export async function pickDesktopDirectory(title?: string): Promise<string | null | undefined> {
  const internals = getTauriInternals();
  if (!internals) return undefined;
  const result = await internals.invoke<{ path?: string | null } | string | null>(
    'desktop_pick_directory',
    title !== undefined ? { title } : {},
  );
  if (typeof result === 'string') return result;
  if (result && typeof result === 'object' && 'path' in result) {
    return typeof result.path === 'string' ? result.path : null;
  }
  return null;
}

export async function pickDesktopExecutable(title?: string): Promise<string | null | undefined> {
  const internals = getTauriInternals();
  if (!internals) return undefined;
  const result = await internals.invoke<{ path?: string | null } | string | null>(
    'desktop_pick_executable',
    title !== undefined ? { title } : {},
  );
  if (typeof result === 'string') return result;
  if (result && typeof result === 'object' && 'path' in result) {
    return typeof result.path === 'string' ? result.path : null;
  }
  return null;
}

export async function invokeWindowControl(
  action: DesktopWindowControlAction,
  direction?: string,
): Promise<unknown> {
  const internals = getTauriInternals();
  if (!internals) return undefined;
  switch (action) {
    case 'minimize':
      return internals.invoke('plugin:window|minimize', { label: 'main' });
    case 'toggleMaximize':
      await internals.invoke('plugin:window|toggle_maximize', { label: 'main' });
      return internals.invoke<boolean>('plugin:window|is_maximized', { label: 'main' });
    case 'close':
      return internals.invoke('plugin:window|close', { label: 'main' });
    case 'startDragging':
      return internals.invoke('plugin:window|start_dragging', { label: 'main' });
    case 'isMaximized':
      return internals.invoke<boolean>('plugin:window|is_maximized', { label: 'main' });
    case 'startResizeDragging':
      return internals.invoke('plugin:window|start_resize_dragging', { label: 'main', value: direction });
  }
}

/** Internal test reset helper to clear singleton bridge state cleanly between test cases. */
export function resetDesktopBridgeForTests(): void {
  for (const cleanup of coreCleanups) cleanup();
  coreCleanups = [];
  coreListenersInstalled = false;
  for (const event of [...nativeListeners.keys()]) {
    releaseNativeListener(event);
  }
  eventListeners.clear();
  capabilities = DEFAULT_CAPABILITIES;
  for (const listener of capabilityListeners) listener();
  bootstrapInFlight = null;
  connectionEventSeq = 0;
  prefsEventSeq = 0;
  windowStateEventSeq = 0;
  cachedMaximized = false;
  cachedSnapMaximizeState = { hovered: false, pressed: false };
  lastAppearanceKey = null;
  lastMetricsKey = null;
  lastDropContextKey = UNSET;
  lastSnapRectKey = null;
}

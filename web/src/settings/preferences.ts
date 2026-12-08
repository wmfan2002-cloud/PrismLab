import { useSyncExternalStore } from 'react';
import {
  getDesktopCapabilities,
  isTauriDesktop,
  listenDesktopEvent,
  subscribeDesktopCapabilities,
  syncDesktopWindowPrefs,
} from '../shell/desktopBridge';

export type ThemePreference = 'system' | 'light' | 'dark';
export type ThemePreset = 'slate' | 'paper' | 'iris' | 'graphite';
export type SurfaceLight = 'off' | 'soft' | 'std';
export type ComposerSkin = 'default' | 'glass' | 'prism' | 'obsidian';
export type ActivityTrailMode = 'off' | 'subtle' | 'beam' | 'aurora';
export type SidebarBeamMode = 'off' | 'sweep' | 'pulse';
export type VisualFxPalette = 'prism' | 'aurora' | 'neon' | 'accent';
export type ReadingWidth = 'standard' | 'wide' | 'full';
export type DensityScale = 'compact' | 'comfortable' | 'cozy';
export type CodeFontPreference = 'default' | 'cascadia' | 'jetbrains' | 'system';
export type CodeFontSize = 12 | 13 | 14 | 15;
export type ToolDetailMode = 'full' | 'concise' | 'hidden';
export type KeepAwakeMode = 'off' | 'auto' | 'on';
export type CloseBehavior = 'ask' | 'tray' | 'quit';
export type NotificationCategory = 'attention' | 'failures' | 'completion';
export type NotificationPreferences = Record<NotificationCategory, boolean> & {
  sound: boolean;
};
export type AppPreferences = {
  theme: ThemePreference;
  themePreset: ThemePreset;
  surfaceLight: SurfaceLight;
  effortSpectrum: boolean;
  composerSkin: ComposerSkin;
  activityTrail: ActivityTrailMode;
  sidebarBeam: SidebarBeamMode;
  visualFxPalette: VisualFxPalette;
  progressOrb: boolean;
  fontSize: 14 | 16 | 18 | 20;
  readingWidth: ReadingWidth;
  density: DensityScale;
  codeFont: CodeFontPreference;
  codeFontSize: CodeFontSize;
  toolDetail: ToolDetailMode;
  reduceMotion: boolean;
  showStatusBar: boolean;
  uiZoom: number;
  notifications: NotificationPreferences;
  closeBehavior: CloseBehavior;
  /** Compatibility mirror of `closeBehavior === 'tray'` for callers that have not migrated yet. */
  closeToTray: boolean;
  alwaysOnTop: boolean;
  keepAwake: KeepAwakeMode;
  /** Hidden developer-only roadmap & implementation-status view in Settings (default false for release users). */
  developerMode: boolean;
};

export const DESKTOP_TITLEBAR_READY = 'prismlab:desktop-titlebar-ready';
export const DESKTOP_TRAY_READY = 'prismlab:desktop-tray-ready';
export const DESKTOP_PIN_READY = 'prismlab:desktop-pin-ready';
export const DESKTOP_AWAKE_READY = 'prismlab:desktop-awake-ready';
export const DESKTOP_ZOOM_READY = 'prismlab:desktop-zoom-ready';
export const DESKTOP_DROP_READY = 'prismlab:desktop-drop-ready';
export const DESKTOP_NOTICES_READY = 'prismlab:desktop-notices-ready';
export const DESKTOP_PIN_CHANGED = 'prismlab:desktop-pin-changed';
export const DESKTOP_TRAY_PREF_CHANGED = 'prismlab:desktop-tray-pref-changed';
export const DESKTOP_CLOSE_BEHAVIOR_CHANGED = 'prismlab:desktop-close-behavior-changed';

declare global {
  interface Window {
    __PRISMLAB_DESKTOP_TITLEBAR_AVAILABLE__?: boolean;
    __PRISMLAB_DESKTOP_TRAY_AVAILABLE__?: boolean;
    __PRISMLAB_DESKTOP_PIN_AVAILABLE__?: boolean;
    __PRISMLAB_DESKTOP_AWAKE_AVAILABLE__?: boolean;
    __PRISMLAB_DESKTOP_ZOOM_AVAILABLE__?: boolean;
    __PRISMLAB_DESKTOP_DROP_AVAILABLE__?: boolean;
    __PRISMLAB_DESKTOP_NOTICES_AVAILABLE__?: boolean;
    __PRISMLAB_DESKTOP_CLOSE_AVAILABLE__?: boolean;
    __PRISMLAB_CLOSE_BEHAVIOR__?: string;
    __PRISMLAB_CLOSE_BEHAVIOR_LISTENER__?: (event: Event) => void;
    __PRISMLAB_DESKTOP_PREFS_UNLISTEN__?: () => void;
  }
}

export function isDesktopShell(): boolean {
  if (typeof window === 'undefined') return false;
  if (isTauriDesktop()) return true;
  const caps = getDesktopCapabilities();
  if (
    caps.titlebar
    || caps.tray
    || caps.pin
    || caps.keepAwake
    || caps.zoom
    || caps.drop
    || caps.notices
    || caps.close
  ) {
    return true;
  }
  return Boolean(
    window.__PRISMLAB_DESKTOP_TITLEBAR_AVAILABLE__ === true
    || window.__PRISMLAB_DESKTOP_TRAY_AVAILABLE__ === true
    || window.__PRISMLAB_DESKTOP_PIN_AVAILABLE__ === true
    || window.__PRISMLAB_DESKTOP_AWAKE_AVAILABLE__ === true
    || window.__PRISMLAB_DESKTOP_ZOOM_AVAILABLE__ === true
    || window.__PRISMLAB_DESKTOP_DROP_AVAILABLE__ === true
    || window.__PRISMLAB_DESKTOP_NOTICES_AVAILABLE__ === true
    || window.__PRISMLAB_DESKTOP_CLOSE_AVAILABLE__ === true,
  );
}

export type DesktopShellCapabilities = {
  available: boolean;
  tray: boolean;
  pin: boolean;
  keepAwake: boolean;
};

export function desktopTrayAvailable(): boolean {
  if (getDesktopCapabilities().tray) return true;
  return typeof window !== 'undefined' && window.__PRISMLAB_DESKTOP_TRAY_AVAILABLE__ === true;
}
export function desktopPinAvailable(): boolean {
  if (getDesktopCapabilities().pin) return true;
  return typeof window !== 'undefined' && window.__PRISMLAB_DESKTOP_PIN_AVAILABLE__ === true;
}
export function desktopKeepAwakeAvailable(): boolean {
  if (getDesktopCapabilities().keepAwake) return true;
  return typeof window !== 'undefined' && window.__PRISMLAB_DESKTOP_AWAKE_AVAILABLE__ === true;
}

function normalizeThemePreset(value: unknown): ThemePreset {
  return value === 'paper' || value === 'iris' || value === 'graphite' ? value : 'slate';
}
function normalizeSurfaceLight(value: unknown): SurfaceLight {
  return value === 'off' || value === 'std' ? value : 'soft';
}
function normalizeComposerSkin(value: unknown): ComposerSkin {
  return value === 'glass' || value === 'prism' || value === 'obsidian' ? value : 'default';
}
function normalizeActivityTrail(value: unknown): ActivityTrailMode {
  return value === 'subtle' || value === 'beam' || value === 'aurora' ? value : 'off';
}
function normalizeSidebarBeam(value: unknown): SidebarBeamMode {
  return value === 'sweep' || value === 'pulse' ? value : 'off';
}
function normalizeVisualFxPalette(value: unknown): VisualFxPalette {
  return value === 'aurora' || value === 'neon' || value === 'accent' ? value : 'prism';
}
function normalizeDensity(value: unknown): DensityScale {
  return value === 'compact' || value === 'cozy' ? value : 'comfortable';
}
function normalizeCodeFont(value: unknown): CodeFontPreference {
  return value === 'cascadia' || value === 'jetbrains' || value === 'system' ? value : 'default';
}
function normalizeCodeFontSize(value: unknown): CodeFontSize {
  return value === 12 || value === 14 || value === 15 ? value : 13;
}
function normalizeToolDetail(value: unknown): ToolDetailMode {
  return value === 'concise' || value === 'hidden' ? value : 'full';
}
function normalizeKeepAwake(value: unknown): KeepAwakeMode {
  return value === 'auto' || value === 'on' ? value : 'off';
}
function isCloseBehavior(value: unknown): value is CloseBehavior {
  return value === 'ask' || value === 'tray' || value === 'quit';
}
function normalizeCloseBehavior(value: unknown): CloseBehavior {
  return isCloseBehavior(value) ? value : 'ask';
}
/** Explicit stored behavior wins (desktop init script seeds localStorage from native store before boot); otherwise fall back to pre-injected native behavior or legacy closeToTray. */
function resolveStoredCloseBehavior(stored: Partial<AppPreferences> | null | undefined): CloseBehavior {
  const explicit = stored?.closeBehavior;
  if (isCloseBehavior(explicit)) return explicit;
  if (typeof window !== 'undefined' && isCloseBehavior(window.__PRISMLAB_CLOSE_BEHAVIOR__)) {
    return window.__PRISMLAB_CLOSE_BEHAVIOR__;
  }
  return stored?.closeToTray === true ? 'tray' : 'ask';
}

export const UI_ZOOM_MIN = 0.8;
export const UI_ZOOM_MAX = 1.5;
export const UI_ZOOM_STEP = 0.1;
export const UI_ZOOM_DEFAULT = 1.0;

export function clampUiZoom(value: unknown): number {
  if (typeof value !== 'number' || !Number.isFinite(value)) return UI_ZOOM_DEFAULT;
  const clamped = Math.min(UI_ZOOM_MAX, Math.max(UI_ZOOM_MIN, value));
  return Math.round(clamped * 100) / 100;
}

export function uiZoomStep(value: number): number {
  const clamped = clampUiZoom(value);
  return Math.min(150, Math.max(80, Math.round(clamped * 10) * 10));
}

export const PREFERENCES_KEY = 'prismlab:preferences:v1';
// Keep the existing theme key so a previously chosen light/dark appearance survives the update.
export const APPEARANCE_KEY = 'prismlab:appearance';
export const APPEARANCE_CHANGED = 'prismlab:appearance-changed';
export const DEFAULT_PREFERENCES: AppPreferences = {
  theme: 'system',
  themePreset: 'slate',
  surfaceLight: 'soft',
  effortSpectrum: true,
  composerSkin: 'default',
  activityTrail: 'off',
  sidebarBeam: 'off',
  visualFxPalette: 'prism',
  progressOrb: false,
  fontSize: 16,
  readingWidth: 'standard',
  density: 'comfortable',
  codeFont: 'default',
  codeFontSize: 13,
  toolDetail: 'full',
  reduceMotion: false,
  showStatusBar: false,
  uiZoom: UI_ZOOM_DEFAULT,
  notifications: { attention: true, failures: true, completion: true, sound: false },
  closeBehavior: 'ask',
  closeToTray: false,
  alwaysOnTop: false,
  keepAwake: 'off',
  developerMode: false,
};

type PreferenceState = { values: AppPreferences; persisted: boolean };
function read(): PreferenceState {
  try {
    const stored: Partial<AppPreferences> = JSON.parse(window.localStorage.getItem(PREFERENCES_KEY) ?? '{}');
    const theme = window.localStorage.getItem(APPEARANCE_KEY);
    const closeBehavior = resolveStoredCloseBehavior(stored);
    return { persisted: true, values: {
      theme: theme === 'light' || theme === 'dark' ? theme : 'system',
      themePreset: normalizeThemePreset(stored?.themePreset),
      surfaceLight: normalizeSurfaceLight(stored?.surfaceLight),
      effortSpectrum: stored?.effortSpectrum !== false,
      composerSkin: normalizeComposerSkin(stored?.composerSkin),
      activityTrail: normalizeActivityTrail(stored?.activityTrail),
      sidebarBeam: normalizeSidebarBeam(stored?.sidebarBeam),
      visualFxPalette: normalizeVisualFxPalette(stored?.visualFxPalette),
      progressOrb: stored?.progressOrb === true,
      fontSize: stored && [14, 16, 18, 20].includes(stored.fontSize ?? 0) ? stored.fontSize! : 16,
      readingWidth: stored?.readingWidth === 'wide' || stored?.readingWidth === 'full' ? stored.readingWidth : 'standard',
      density: normalizeDensity(stored?.density),
      codeFont: normalizeCodeFont(stored?.codeFont),
      codeFontSize: normalizeCodeFontSize(stored?.codeFontSize),
      toolDetail: normalizeToolDetail(stored?.toolDetail),
      reduceMotion: stored?.reduceMotion === true,
      showStatusBar: stored?.showStatusBar === true,
      uiZoom: clampUiZoom(stored?.uiZoom),
      notifications: {
        attention: stored?.notifications?.attention !== false,
        failures: stored?.notifications?.failures !== false,
        completion: stored?.notifications?.completion !== false,
        sound: stored?.notifications?.sound === true,
      },
      closeBehavior,
      closeToTray: closeBehavior === 'tray',
      alwaysOnTop: stored?.alwaysOnTop === true,
      keepAwake: normalizeKeepAwake(stored?.keepAwake),
      developerMode: stored?.developerMode === true,
    } };
  } catch { return { values: { ...DEFAULT_PREFERENCES, notifications: { ...DEFAULT_PREFERENCES.notifications } }, persisted: false }; }
}

/** Reflect the tri-state close behavior on the root element for native shell and CSS consumers. */
function applyCloseBehaviorDataset(behavior: CloseBehavior) {
  if (typeof document === 'undefined') return;
  const root = document.documentElement;
  root.dataset.closeBehavior = behavior;
  root.dataset.closeToTray = String(behavior === 'tray');
}

let applyingDesktopCloseBehavior = false;
let applyingNativePrefs = false;

function handleDesktopCloseBehaviorChanged(event: Event) {
  const detail = (event as CustomEvent<{ behavior?: unknown }>).detail;
  const behavior = detail?.behavior;
  if (!isCloseBehavior(behavior)) return;
  // Rust's close prompt owns the native choice; mirror it into the persisted preference.
  applyingDesktopCloseBehavior = true;
  try {
    updateAppPreferences({ closeBehavior: behavior });
  } finally {
    // The desktop bridge also emits the legacy tray mirror event in the same task; let it restate the mirror
    // value without overwriting the authoritative tri-state (notably a remembered 'quit').
    queueMicrotask(() => { applyingDesktopCloseBehavior = false; });
  }
}

function handleDesktopPrefsChanged(payload: {
  alwaysOnTop?: boolean;
  keepAwake?: KeepAwakeMode;
  closeBehavior?: CloseBehavior;
}) {
  if (!payload || typeof payload !== 'object') return;
  const patch: Partial<AppPreferences> = {};
  if (isCloseBehavior(payload.closeBehavior)) patch.closeBehavior = payload.closeBehavior;
  if (typeof payload.alwaysOnTop === 'boolean') patch.alwaysOnTop = payload.alwaysOnTop;
  if (payload.keepAwake === 'off' || payload.keepAwake === 'auto' || payload.keepAwake === 'on') {
    patch.keepAwake = payload.keepAwake;
  }
  if (Object.keys(patch).length === 0) return;
  applyingNativePrefs = true;
  try {
    updateAppPreferences(patch);
  } finally {
    applyingNativePrefs = false;
  }
}

let state = read();
applyCloseBehaviorDataset(state.values.closeBehavior);
if (typeof window !== 'undefined') {
  // Register exactly once per window: replace a handler left by a hot-reload/re-evaluation instead of stacking listeners.
  const previous = window.__PRISMLAB_CLOSE_BEHAVIOR_LISTENER__;
  if (previous) window.removeEventListener(DESKTOP_CLOSE_BEHAVIOR_CHANGED, previous);
  window.__PRISMLAB_CLOSE_BEHAVIOR_LISTENER__ = handleDesktopCloseBehaviorChanged;
  window.addEventListener(DESKTOP_CLOSE_BEHAVIOR_CHANGED, handleDesktopCloseBehaviorChanged);
  window.__PRISMLAB_DESKTOP_PREFS_UNLISTEN__?.();
  window.__PRISMLAB_DESKTOP_PREFS_UNLISTEN__ = listenDesktopEvent('desktop:prefs-changed', handleDesktopPrefsChanged);
}
const listeners = new Set<() => void>();
const snapshot = () => state;
function changed() { for (const listener of listeners) listener(); }
function storage(event: StorageEvent) {
  if (event.key !== null && event.key !== APPEARANCE_KEY && event.key !== PREFERENCES_KEY) return;
  state = read();
  applyCloseBehaviorDataset(state.values.closeBehavior);
  changed();
}
function subscribe(listener: () => void) {
  if (!listeners.size) window.addEventListener('storage', storage);
  listeners.add(listener);
  return () => { listeners.delete(listener); if (!listeners.size) window.removeEventListener('storage', storage); };
}

export function getAppPreferences() { return state.values; }
export function updateAppPreferences(patch: Partial<AppPreferences>) {
  // `closeBehavior` is authoritative; a legacy `closeToTray` write maps back to 'tray'/'ask'.
  // While the desktop bridge delivers one close decision, its follow-up mirror event restates the value just
  // applied, so it must not collapse a remembered 'quit' back to 'ask'.
  const closeBehavior: CloseBehavior = patch.closeBehavior !== undefined
    ? normalizeCloseBehavior(patch.closeBehavior)
    : patch.closeToTray === undefined
      ? state.values.closeBehavior
      : applyingDesktopCloseBehavior && patch.closeToTray === state.values.closeToTray
        ? state.values.closeBehavior
        : patch.closeToTray === true
          ? 'tray'
          : 'ask';
  const values: AppPreferences = {
    ...state.values,
    ...patch,
    themePreset: patch.themePreset !== undefined ? normalizeThemePreset(patch.themePreset) : state.values.themePreset,
    surfaceLight: patch.surfaceLight !== undefined ? normalizeSurfaceLight(patch.surfaceLight) : state.values.surfaceLight,
    effortSpectrum: patch.effortSpectrum !== undefined ? patch.effortSpectrum === true : state.values.effortSpectrum,
    composerSkin: patch.composerSkin !== undefined ? normalizeComposerSkin(patch.composerSkin) : state.values.composerSkin,
    activityTrail: patch.activityTrail !== undefined ? normalizeActivityTrail(patch.activityTrail) : state.values.activityTrail,
    sidebarBeam: patch.sidebarBeam !== undefined ? normalizeSidebarBeam(patch.sidebarBeam) : state.values.sidebarBeam,
    visualFxPalette: patch.visualFxPalette !== undefined ? normalizeVisualFxPalette(patch.visualFxPalette) : state.values.visualFxPalette,
    progressOrb: patch.progressOrb !== undefined ? patch.progressOrb === true : state.values.progressOrb,
    density: patch.density !== undefined ? normalizeDensity(patch.density) : state.values.density,
    codeFont: patch.codeFont !== undefined ? normalizeCodeFont(patch.codeFont) : state.values.codeFont,
    codeFontSize: patch.codeFontSize !== undefined ? normalizeCodeFontSize(patch.codeFontSize) : state.values.codeFontSize,
    toolDetail: patch.toolDetail !== undefined ? normalizeToolDetail(patch.toolDetail) : state.values.toolDetail,
    uiZoom: patch.uiZoom !== undefined ? clampUiZoom(patch.uiZoom) : state.values.uiZoom,
    showStatusBar: patch.showStatusBar !== undefined ? patch.showStatusBar === true : state.values.showStatusBar,
    notifications: patch.notifications ? { ...state.values.notifications, ...patch.notifications } : state.values.notifications,
    closeBehavior,
    closeToTray: closeBehavior === 'tray',
    alwaysOnTop: patch.alwaysOnTop !== undefined ? patch.alwaysOnTop === true : state.values.alwaysOnTop,
    keepAwake: patch.keepAwake !== undefined ? normalizeKeepAwake(patch.keepAwake) : state.values.keepAwake,
    developerMode: patch.developerMode !== undefined ? patch.developerMode === true : state.values.developerMode,
  };
  let persisted = true;
  try {
    const { theme, ...settings } = values;
    window.localStorage.setItem(PREFERENCES_KEY, JSON.stringify(settings));
    if (theme === 'system') window.localStorage.removeItem(APPEARANCE_KEY);
    else window.localStorage.setItem(APPEARANCE_KEY, theme);
  } catch { persisted = false; }
  const previousCloseBehavior = state.values.closeBehavior;
  applyCloseBehaviorDataset(closeBehavior);
  state = { values, persisted }; changed();
  if (
    !applyingNativePrefs
    && !applyingDesktopCloseBehavior
    && isTauriDesktop()
    && (patch.closeBehavior !== undefined || patch.closeToTray !== undefined)
    && closeBehavior !== previousCloseBehavior
  ) {
    void syncDesktopWindowPrefs({ closeBehavior });
  }
}

export function stepUiZoom(delta: number): number {
  const next = clampUiZoom(state.values.uiZoom + delta);
  updateAppPreferences({ uiZoom: next });
  return next;
}

export function resetUiZoom(): number {
  updateAppPreferences({ uiZoom: UI_ZOOM_DEFAULT });
  return UI_ZOOM_DEFAULT;
}

/** Display and notification preferences belong to this browser / desktop WebView, across its Projects. */
export function useAppPreferences() {
  const current = useSyncExternalStore(subscribe, snapshot, snapshot);
  return { preferences: current.values, persisted: current.persisted, update: updateAppPreferences };
}

function buildDesktopCapabilities(): DesktopShellCapabilities {
  const tray = desktopTrayAvailable();
  const pin = desktopPinAvailable();
  const keepAwake = desktopKeepAwakeAvailable();
  return { available: tray || pin || keepAwake, tray, pin, keepAwake };
}

let desktopCapabilitiesSnapshot: DesktopShellCapabilities = buildDesktopCapabilities();
const desktopCapabilitiesListeners = new Set<() => void>();

function readDesktopCapabilitiesSnapshot(): DesktopShellCapabilities {
  const tray = desktopTrayAvailable();
  const pin = desktopPinAvailable();
  const keepAwake = desktopKeepAwakeAvailable();
  const available = tray || pin || keepAwake;
  if (
    desktopCapabilitiesSnapshot.available !== available ||
    desktopCapabilitiesSnapshot.tray !== tray ||
    desktopCapabilitiesSnapshot.pin !== pin ||
    desktopCapabilitiesSnapshot.keepAwake !== keepAwake
  ) {
    desktopCapabilitiesSnapshot = { available, tray, pin, keepAwake };
  }
  return desktopCapabilitiesSnapshot;
}

function handleDesktopCapabilitiesReady() {
  const previous = desktopCapabilitiesSnapshot;
  const next = readDesktopCapabilitiesSnapshot();
  if (previous !== next) {
    for (const listener of desktopCapabilitiesListeners) listener();
  }
}

export function getDesktopShellCapabilities(): DesktopShellCapabilities {
  return readDesktopCapabilitiesSnapshot();
}

let desktopCapabilitiesBridgeUnsub: (() => void) | null = null;

export function subscribeDesktopShellCapabilities(listener: () => void): () => void {
  if (typeof window === 'undefined') return () => undefined;
  if (!desktopCapabilitiesListeners.size) {
    window.addEventListener(DESKTOP_TRAY_READY, handleDesktopCapabilitiesReady);
    window.addEventListener(DESKTOP_PIN_READY, handleDesktopCapabilitiesReady);
    window.addEventListener(DESKTOP_AWAKE_READY, handleDesktopCapabilitiesReady);
    desktopCapabilitiesBridgeUnsub = subscribeDesktopCapabilities(handleDesktopCapabilitiesReady);
  }
  desktopCapabilitiesListeners.add(listener);
  return () => {
    desktopCapabilitiesListeners.delete(listener);
    if (!desktopCapabilitiesListeners.size) {
      window.removeEventListener(DESKTOP_TRAY_READY, handleDesktopCapabilitiesReady);
      window.removeEventListener(DESKTOP_PIN_READY, handleDesktopCapabilitiesReady);
      window.removeEventListener(DESKTOP_AWAKE_READY, handleDesktopCapabilitiesReady);
      desktopCapabilitiesBridgeUnsub?.();
      desktopCapabilitiesBridgeUnsub = null;
    }
  };
}

/** Subscribes to native desktop shell feature flags (system tray, window pin, keep-awake). */
export function useDesktopShellCapabilities(): DesktopShellCapabilities {
  return useSyncExternalStore(
    subscribeDesktopShellCapabilities,
    getDesktopShellCapabilities,
    getDesktopShellCapabilities,
  );
}

const DESKTOP_SHELL_READY_EVENTS = [
  DESKTOP_TITLEBAR_READY,
  DESKTOP_TRAY_READY,
  DESKTOP_PIN_READY,
  DESKTOP_AWAKE_READY,
  DESKTOP_ZOOM_READY,
  DESKTOP_DROP_READY,
  DESKTOP_NOTICES_READY,
] as const;

let desktopShellSnapshot = isDesktopShell();
const desktopShellListeners = new Set<() => void>();
let desktopShellBridgeUnsub: (() => void) | null = null;

function readDesktopShellSnapshot(): boolean {
  const next = isDesktopShell();
  if (next !== desktopShellSnapshot) desktopShellSnapshot = next;
  return desktopShellSnapshot;
}

function handleDesktopShellReady() {
  const previous = desktopShellSnapshot;
  const next = readDesktopShellSnapshot();
  if (previous !== next) {
    for (const listener of desktopShellListeners) listener();
  }
}

export function subscribeDesktopShell(listener: () => void): () => void {
  if (typeof window === 'undefined') return () => undefined;
  if (!desktopShellListeners.size) {
    for (const eventName of DESKTOP_SHELL_READY_EVENTS) {
      window.addEventListener(eventName, handleDesktopShellReady);
    }
    desktopShellBridgeUnsub = subscribeDesktopCapabilities(handleDesktopShellReady);
  }
  desktopShellListeners.add(listener);
  return () => {
    desktopShellListeners.delete(listener);
    if (!desktopShellListeners.size) {
      for (const eventName of DESKTOP_SHELL_READY_EVENTS) {
        window.removeEventListener(eventName, handleDesktopShellReady);
      }
      desktopShellBridgeUnsub?.();
      desktopShellBridgeUnsub = null;
    }
  };
}

/** Reactive subscription for whether the UI is hosted inside the native desktop Tauri shell. */
export function useIsDesktopShell(): boolean {
  return useSyncExternalStore(
    subscribeDesktopShell,
    readDesktopShellSnapshot,
    readDesktopShellSnapshot,
  );
}

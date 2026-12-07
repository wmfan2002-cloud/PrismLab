import { useEffect, useRef, useState } from 'react';
import {
  APPEARANCE_CHANGED,
  DESKTOP_PIN_CHANGED,
  DESKTOP_TRAY_PREF_CHANGED,
  clampUiZoom,
  getAppPreferences,
  uiZoomStep,
  useAppPreferences,
  useDesktopShellCapabilities,
} from '../settings/preferences';
import {
  getDesktopCapabilities,
  isTauriDesktop,
  listenDesktopEvent,
  subscribeDesktopCapabilities,
  syncDesktopAppearance,
  syncDesktopShellMetrics,
  syncDesktopWindowPrefs,
} from './desktopBridge';
import { installBackgroundRest } from './motion';
import { getStatusBarMetrics, publishStatusBarMetrics, subscribeStatusBarMetrics } from './statusBarContext';
import { applyThemeWithTransition } from './themeTransition';

export type Appearance = 'light' | 'dark';

const DESKTOP_ZOOM_READY = 'prismlab:desktop-zoom-ready';
declare global {
  interface Window { __PRISMLAB_DESKTOP_ZOOM_AVAILABLE__?: boolean }
}

/** Appearance is a local display preference; it never changes the Project or its authorization. */
export function useAppearance() {
  const { preferences, update } = useAppPreferences();
  const desktopCapabilities = useDesktopShellCapabilities();
  const choice = preferences.theme;
  const preset = preferences.themePreset;
  const [systemDark, setSystemDark] = useState(() => window.matchMedia('(prefers-color-scheme: dark)').matches);
  const [nativeZoom, setNativeZoom] = useState(
    () =>
      getDesktopCapabilities().zoom
      || (typeof window !== 'undefined' && window.__PRISMLAB_DESKTOP_ZOOM_AVAILABLE__ === true),
  );
  const appearance: Appearance = choice === 'system' ? (systemDark ? 'dark' : 'light') : choice;
  const previousThemeKey = useRef<string | null>(null);
  const lastNativeWindowPrefs = useRef<{ alwaysOnTop: boolean; keepAwake: 'off' | 'auto' | 'on' } | null>(null);
  useEffect(() => installBackgroundRest(), []);
  useEffect(() => {
    const syncNativeZoom = () =>
      setNativeZoom(
        getDesktopCapabilities().zoom
        || (typeof window !== 'undefined' && window.__PRISMLAB_DESKTOP_ZOOM_AVAILABLE__ === true),
      );
    syncNativeZoom();
    window.addEventListener(DESKTOP_ZOOM_READY, syncNativeZoom);
    const unsubCaps = subscribeDesktopCapabilities(syncNativeZoom);
    return () => {
      window.removeEventListener(DESKTOP_ZOOM_READY, syncNativeZoom);
      unsubCaps();
    };
  }, []);
  useEffect(() => {
    const onPinChanged = (event: Event) => {
      const detail = (event as CustomEvent<{ alwaysOnTop?: unknown }>).detail;
      if (typeof detail?.alwaysOnTop === 'boolean') {
        document.documentElement.dataset.alwaysOnTop = String(detail.alwaysOnTop);
        lastNativeWindowPrefs.current = {
          alwaysOnTop: detail.alwaysOnTop,
          keepAwake: lastNativeWindowPrefs.current?.keepAwake ?? getAppPreferences().keepAwake,
        };
        update({ alwaysOnTop: detail.alwaysOnTop });
      }
    };
    const onTrayPrefChanged = (event: Event) => {
      const detail = (event as CustomEvent<{ closeToTray?: unknown }>).detail;
      if (typeof detail?.closeToTray === 'boolean') {
        document.documentElement.dataset.closeToTray = String(detail.closeToTray);
        update({ closeToTray: detail.closeToTray });
      }
    };
    const unsubPrefs = listenDesktopEvent('desktop:prefs-changed', detail => {
      if (!detail || typeof detail !== 'object') return;
      const patch: Partial<{
        alwaysOnTop: boolean;
        keepAwake: 'off' | 'auto' | 'on';
        closeBehavior: 'ask' | 'tray' | 'quit';
      }> = {};
      if (typeof detail.alwaysOnTop === 'boolean') {
        document.documentElement.dataset.alwaysOnTop = String(detail.alwaysOnTop);
        patch.alwaysOnTop = detail.alwaysOnTop;
      }
      if (detail.keepAwake === 'off' || detail.keepAwake === 'auto' || detail.keepAwake === 'on') {
        document.documentElement.dataset.keepAwake = detail.keepAwake;
        patch.keepAwake = detail.keepAwake;
      }
      if (
        detail.closeBehavior === 'ask'
        || detail.closeBehavior === 'tray'
        || detail.closeBehavior === 'quit'
      ) {
        patch.closeBehavior = detail.closeBehavior;
      }
      if (patch.alwaysOnTop !== undefined || patch.keepAwake !== undefined) {
        const current = getAppPreferences();
        lastNativeWindowPrefs.current = {
          alwaysOnTop: patch.alwaysOnTop ?? lastNativeWindowPrefs.current?.alwaysOnTop ?? current.alwaysOnTop,
          keepAwake: patch.keepAwake ?? lastNativeWindowPrefs.current?.keepAwake ?? current.keepAwake,
        };
      }
      if (Object.keys(patch).length > 0) {
        update(patch);
      }
    });
    window.addEventListener(DESKTOP_PIN_CHANGED, onPinChanged);
    window.addEventListener(DESKTOP_TRAY_PREF_CHANGED, onTrayPrefChanged);
    return () => {
      window.removeEventListener(DESKTOP_PIN_CHANGED, onPinChanged);
      window.removeEventListener(DESKTOP_TRAY_PREF_CHANGED, onTrayPrefChanged);
      unsubPrefs();
    };
  }, [update]);
  useEffect(() => {
    const media = window.matchMedia('(prefers-color-scheme: dark)');
    const updateSystem = (event: MediaQueryListEvent) => setSystemDark(event.matches);
    media.addEventListener('change', updateSystem);
    return () => media.removeEventListener('change', updateSystem);
  }, []);
  useEffect(() => {
    const themeKey = `${appearance}:${preset}`;
    const animate = previousThemeKey.current !== null && previousThemeKey.current !== themeKey;
    previousThemeKey.current = themeKey;
    applyThemeWithTransition(() => {
      const root = document.documentElement;
      root.dataset.theme = appearance;
      // Desktop reads both values: a resolved dark/light value must not pin a system-following native window.
      root.dataset.themePreference = choice;
      root.dataset.themePreset = preset;
      document.querySelector('meta[name="theme-color"]')?.setAttribute('content', getComputedStyle(root).getPropertyValue('--color-canvas').trim());
      window.dispatchEvent(new CustomEvent(APPEARANCE_CHANGED, { detail: { preference: choice, appearance, preset } }));
    }, animate);
  }, [appearance, choice, preset]);
  useEffect(() => {
    const root = document.documentElement;
    root.dataset.light = preferences.surfaceLight;
    root.dataset.effortSpectrum = preferences.effortSpectrum ? 'on' : 'off';
    root.dataset.composerSkin = preferences.composerSkin;
    root.dataset.activityTrail = preferences.activityTrail;
    root.dataset.sidebarBeam = preferences.sidebarBeam;
    root.dataset.fxPalette = preferences.visualFxPalette;
    root.dataset.progressOrb = preferences.progressOrb ? 'on' : 'off';
    root.dataset.fontSize = String(preferences.fontSize);
    root.dataset.readingWidth = preferences.readingWidth;
    root.dataset.density = preferences.density;
    root.dataset.codeFont = preferences.codeFont;
    root.dataset.codeSize = String(preferences.codeFontSize);
    root.dataset.toolDetail = preferences.toolDetail;
    root.dataset.reducedMotion = String(preferences.reduceMotion);
    root.dataset.statusbar = preferences.showStatusBar ? 'shown' : 'hidden';
  }, [
    preferences.surfaceLight,
    preferences.effortSpectrum,
    preferences.composerSkin,
    preferences.activityTrail,
    preferences.sidebarBeam,
    preferences.visualFxPalette,
    preferences.progressOrb,
    preferences.fontSize,
    preferences.readingWidth,
    preferences.density,
    preferences.codeFont,
    preferences.codeFontSize,
    preferences.toolDetail,
    preferences.reduceMotion,
    preferences.showStatusBar,
  ]);
  useEffect(() => {
    const root = document.documentElement;
    root.dataset.closeToTray = String(preferences.closeToTray);
    root.dataset.alwaysOnTop = String(preferences.alwaysOnTop);
    root.dataset.keepAwake = preferences.keepAwake;
  }, [preferences.closeToTray, preferences.alwaysOnTop, preferences.keepAwake]);
  useEffect(() => {
    if (!isTauriDesktop()) return;
    const prev = lastNativeWindowPrefs.current;
    if (prev && prev.alwaysOnTop === preferences.alwaysOnTop && prev.keepAwake === preferences.keepAwake) {
      return;
    }
    lastNativeWindowPrefs.current = {
      alwaysOnTop: preferences.alwaysOnTop,
      keepAwake: preferences.keepAwake,
    };
    void syncDesktopWindowPrefs({
      alwaysOnTop: preferences.alwaysOnTop,
      keepAwake: preferences.keepAwake,
    });
  }, [preferences.alwaysOnTop, preferences.keepAwake]);
  useEffect(() => {
    const root = document.documentElement;
    const zoom = clampUiZoom(preferences.uiZoom);
    root.dataset.uiZoom = String(Math.round(zoom * 100) / 100);
    // Avoid double-zooming when the native desktop shell drives WebView zoom directly.
    if (nativeZoom) {
      delete root.dataset.zoomStep;
    } else {
      root.dataset.zoomStep = String(uiZoomStep(zoom));
    }
    syncDesktopAppearance({
      preference: choice,
      resolved: appearance,
      uiZoom: zoom,
    });
  }, [appearance, choice, preferences.uiZoom, nativeZoom]);
  useEffect(() => {
    if (!isTauriDesktop()) return;
    const pushMetrics = () => {
      const metrics = getStatusBarMetrics();
      const rawCount = typeof document !== 'undefined' ? document.documentElement.dataset.attentionCount : undefined;
      const parsedCount = rawCount !== undefined ? Number(rawCount) : NaN;
      const attentionCount = Number.isFinite(parsedCount) && parsedCount >= 0 ? Math.floor(parsedCount) : metrics.pendingCount;
      const rawUrgent = typeof document !== 'undefined' ? document.documentElement.dataset.attentionUrgent : undefined;
      const attentionUrgent =
        rawUrgent !== undefined
          ? rawUrgent === '1' || rawUrgent === 'true'
          : attentionCount > 0 || metrics.attentionFailures > 0;
      syncDesktopShellMetrics({
        activeAgents: metrics.activeAgents,
        attentionCount,
        attentionUrgent,
        attentionFailures: metrics.attentionFailures,
      });
    };
    pushMetrics();
    return subscribeStatusBarMetrics(pushMetrics);
  }, []);
  useEffect(() => {
    publishStatusBarMetrics({
      alwaysOnTop: preferences.alwaysOnTop,
      pinAvailable: desktopCapabilities.pin,
      keepAwakeMode: preferences.keepAwake,
      keepAwakeAvailable: desktopCapabilities.keepAwake,
      uiZoom: clampUiZoom(preferences.uiZoom),
    });
  }, [
    preferences.alwaysOnTop,
    preferences.keepAwake,
    preferences.uiZoom,
    desktopCapabilities.pin,
    desktopCapabilities.keepAwake,
  ]);
  function toggle() {
    update({ theme: appearance === 'dark' ? 'light' : 'dark' });
  }
  return { appearance, choice, preset, toggle, uiZoom: preferences.uiZoom };
}

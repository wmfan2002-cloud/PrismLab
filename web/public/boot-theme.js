/*
 * First-paint appearance bootstrap. Runs synchronously from the document head before the app bundle, so the first
 * frame already has the persisted theme and never flashes white. Same-origin external file only (CSP script-src
 * 'self'), no dependencies, and must never throw into the page: every read is guarded.
 */
(function () {
  'use strict';

  try {
    var root = document.documentElement;

    var appearance = null;
    try {
      appearance = window.localStorage.getItem('prismlab:appearance');
    } catch (error) {
      appearance = null;
    }

    var preferences = {};
    try {
      var raw = window.localStorage.getItem('prismlab:preferences:v1');
      var parsed = raw ? JSON.parse(raw) : null;
      if (parsed && typeof parsed === 'object') preferences = parsed;
    } catch (error) {
      preferences = {};
    }

    var systemDark = false;
    try {
      systemDark = window.matchMedia('(prefers-color-scheme: dark)').matches;
    } catch (error) {
      systemDark = false;
    }

    var theme = appearance === 'light' || appearance === 'dark'
      ? appearance
      : (systemDark ? 'dark' : 'light');

    var themePreset = preferences.themePreset;
    if (themePreset !== 'paper' && themePreset !== 'iris' && themePreset !== 'graphite') themePreset = 'slate';

    var surfaceLight = preferences.surfaceLight;
    if (surfaceLight !== 'off' && surfaceLight !== 'std') surfaceLight = 'soft';

    var density = preferences.density;
    if (density !== 'compact' && density !== 'cozy') density = 'comfortable';

    var reducedMotion = preferences.reduceMotion === true || preferences.reducedMotion === true;

    root.dataset.theme = theme;
    root.dataset.themePreset = themePreset;
    root.dataset.light = surfaceLight;
    root.dataset.density = density;
    root.dataset.reducedMotion = reducedMotion ? 'true' : 'false';

    var meta = document.querySelector('meta[name="theme-color"]');
    if (!meta) {
      meta = document.createElement('meta');
      meta.setAttribute('name', 'theme-color');
      document.head.appendChild(meta);
    }
    meta.setAttribute('content', theme === 'dark' ? '#0e0e10' : '#fcfcfd');
  } catch (error) {
    /* Never block first paint. */
  }
})();

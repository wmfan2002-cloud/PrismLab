// Evaluated by appearance.rs only on the current, authenticated sidecar page.
// This bridge stores page-local geometry; no app command or event IPC is involved.
(() => {
  if (!window.__PRISMLAB_SNAP_LAYOUTS__) {
    let supplied;
    const bridge = Object.freeze({
      setMaximizeRect(rect) {
        if (rect === null) {
          supplied = null;
          return;
        }
        const keys = ['x', 'y', 'width', 'height'];
        if (!rect || keys.some(key => !Number.isFinite(rect[key]))
            || rect.width <= 0 || rect.height <= 0) {
          throw new TypeError('Snap maximize rect requires finite physical x/y/width/height.');
        }
        supplied = {
          rect: Object.fromEntries(keys.map(key => [key, rect[key]])),
          width: innerWidth, height: innerHeight, scale: devicePixelRatio,
        };
      },
      resetMaximizeRect() { supplied = undefined; },
      read() {
        const scale = devicePixelRatio;
        const viewportWidth = innerWidth * scale;
        const viewportHeight = innerHeight * scale;
        const frame = { viewportWidth, viewportHeight, scale };
        if (supplied === null) return { ...frame, enabled: false, rect: null };
        if (supplied && supplied.width === innerWidth && supplied.height === innerHeight
            && supplied.scale === scale) {
          return { ...frame, enabled: true, rect: supplied.rect };
        }
        // A resized or re-scaled page must not reuse an old explicit rectangle.
        supplied = undefined;
        const bar = document.querySelector('.integrated-titlebar[data-desktop-titlebar="true"]');
        if (!bar || !bar.getClientRects().length || document.fullscreenElement) {
          return { ...frame, enabled: false, rect: null };
        }
        const button = bar.querySelector('[data-prismlab-snap-maximize]')
          ?? bar.querySelector('.titlebar-window-controls > .titlebar-win-btn:nth-of-type(2)');
        if (!button) return { ...frame, enabled: true, rect: null };
        const bounds = button.getBoundingClientRect();
        const visible = bounds.width > 0 && bounds.height > 0
          && !button.disabled && getComputedStyle(button).visibility === 'visible';
        // Respect modal overlays and the existing top-edge resize grip.
        const target = document.elementFromPoint(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
        if (!visible || !target || !button.contains(target)) {
          return { ...frame, enabled: false, rect: null };
        }
        return {
          ...frame, enabled: true,
          rect: { x: bounds.x * scale, y: bounds.y * scale,
            width: bounds.width * scale, height: bounds.height * scale },
        };
      },
    });
    window.__PRISMLAB_SNAP_LAYOUTS__ = bridge;
    window.dispatchEvent(new Event('prismlab:snap-layouts-ready'));
  }
  return window.__PRISMLAB_SNAP_LAYOUTS__.read();
})()

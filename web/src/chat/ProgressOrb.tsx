import { useEffect, useRef } from 'react';
import { motionReduced } from '../shell/motion';

export type ProgressOrbPhase = 'thinking' | 'working' | 'searching' | 'streaming' | 'idle';

export type ProgressOrbProps = {
  active: boolean;
  phase?: ProgressOrbPhase;
  className?: string;
};

type RgbTuple = [number, number, number];

type Particle = {
  x: number;
  y: number;
  z: number;
  unitX: number;
  unitY: number;
  unitZ: number;
  theta: number;
  phi: number;
  ring: number;
  colorSlot: 0 | 1 | 2;
  sizeBias: number;
};

type ProjectedParticle = {
  sx: number;
  sy: number;
  z: number;
  radius: number;
  alpha: number;
  colorSlot: 0 | 1 | 2;
};

const CANVAS_SIZE = 36;
const PARTICLE_COUNT = 112;
const GOLDEN_ANGLE = Math.PI * (3 - Math.sqrt(5));
const FOV = 3.1;

const LIGHT_FALLBACK_PALETTE: [RgbTuple, RgbTuple, RgbTuple] = [
  [37, 99, 235],
  [124, 58, 237],
  [219, 39, 119],
];

const DARK_FALLBACK_PALETTE: [RgbTuple, RgbTuple, RgbTuple] = [
  [96, 165, 250],
  [167, 139, 250],
  [244, 114, 182],
];

function parseColorToRgb(raw: string): RgbTuple | null {
  const value = raw.trim();
  if (!value) return null;
  if (value.startsWith('#')) {
    const hex = value.slice(1);
    if (hex.length === 3) {
      const r = Number.parseInt(hex[0] + hex[0], 16);
      const g = Number.parseInt(hex[1] + hex[1], 16);
      const b = Number.parseInt(hex[2] + hex[2], 16);
      if (Number.isFinite(r) && Number.isFinite(g) && Number.isFinite(b)) return [r, g, b];
    } else if (hex.length === 6 || hex.length === 8) {
      const r = Number.parseInt(hex.slice(0, 2), 16);
      const g = Number.parseInt(hex.slice(2, 4), 16);
      const b = Number.parseInt(hex.slice(4, 6), 16);
      if (Number.isFinite(r) && Number.isFinite(g) && Number.isFinite(b)) return [r, g, b];
    }
    return null;
  }
  const rgbMatch = value.match(/^rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)/i);
  if (rgbMatch) {
    const r = Math.round(Number(rgbMatch[1]));
    const g = Math.round(Number(rgbMatch[2]));
    const b = Math.round(Number(rgbMatch[3]));
    if (Number.isFinite(r) && Number.isFinite(g) && Number.isFinite(b)) {
      return [
        Math.max(0, Math.min(255, r)),
        Math.max(0, Math.min(255, g)),
        Math.max(0, Math.min(255, b)),
      ];
    }
  }
  return null;
}

function readOrbPalette(): { dark: boolean; colors: [RgbTuple, RgbTuple, RgbTuple] } {
  if (typeof document === 'undefined' || typeof window === 'undefined') {
    return { dark: false, colors: LIGHT_FALLBACK_PALETTE };
  }
  const root = document.documentElement;
  const dark = root.dataset.theme === 'dark';
  const fallback = dark ? DARK_FALLBACK_PALETTE : LIGHT_FALLBACK_PALETTE;
  if (typeof window.getComputedStyle !== 'function') {
    return { dark, colors: fallback };
  }
  const computed = window.getComputedStyle(root);
  const c0 = parseColorToRgb(computed.getPropertyValue('--fx-c0'))
    ?? parseColorToRgb(computed.getPropertyValue('--color-accent'))
    ?? fallback[0];
  const c1 = parseColorToRgb(computed.getPropertyValue('--fx-c1')) ?? fallback[1];
  const c2 = parseColorToRgb(computed.getPropertyValue('--fx-c2')) ?? fallback[2];
  return { dark, colors: [c0, c1, c2] };
}

function createParticles(): Particle[] {
  const items: Particle[] = [];
  for (let i = 0; i < PARTICLE_COUNT; i++) {
    const ratio = (i + 0.5) / PARTICLE_COUNT;
    const y = 1 - 2 * ratio;
    const radiusAtY = Math.sqrt(Math.max(0, 1 - y * y));
    const theta = GOLDEN_ANGLE * i;
    const x = Math.cos(theta) * radiusAtY;
    const z = Math.sin(theta) * radiusAtY;
    items.push({
      x,
      y,
      z,
      unitX: x,
      unitY: y,
      unitZ: z,
      theta,
      phi: Math.acos(Math.max(-1, Math.min(1, y))),
      ring: i % 2,
      colorSlot: (i % 3) as 0 | 1 | 2,
      sizeBias: 0.78 + ((i * 29) % 100) / 210,
    });
  }
  return items;
}

function targetForParticle(
  p: Particle,
  index: number,
  phase: ProgressOrbPhase,
  timeSec: number,
): [number, number, number] {
  const frac = index / PARTICLE_COUNT;
  if (phase === 'working') {
    // Interlocking twin gyroscopic rings orbiting in 3D
    const angle = frac * Math.PI * 4 + timeSec * (p.ring === 0 ? 1.85 : -1.55);
    const tube = 0.16 * Math.sin(index * 1.7 + timeSec * 2.4);
    const major = 0.86 + tube;
    const lx = Math.cos(angle) * major;
    const ly = Math.sin(angle) * major;
    const lz = 0.18 * Math.cos(index * 2.1 - timeSec * 2.1);
    const tilt = p.ring === 0 ? 0.62 : -0.68;
    const cosT = Math.cos(tilt);
    const sinT = Math.sin(tilt);
    return [lx, ly * cosT - lz * sinT, ly * sinT + lz * cosT];
  }
  if (phase === 'searching') {
    // Concentric radar spiral shell with pulsing outward scan wave
    const sweep = (timeSec * 1.65 + frac * Math.PI * 2) % (Math.PI * 2);
    const wave = 0.78 + 0.24 * Math.sin(p.phi * 3.0 - timeSec * 3.4);
    const spin = p.theta + timeSec * 1.15;
    const bandR = Math.sin(p.phi) * wave;
    return [
      Math.cos(spin + sweep * 0.08) * bandR,
      Math.cos(p.phi) * wave,
      Math.sin(spin + sweep * 0.08) * bandR,
    ];
  }
  if (phase === 'streaming') {
    // Flowing double-helix wave ribbon
    const strand = p.ring === 0 ? 0 : Math.PI;
    const span = frac * 2 - 1;
    const twist = span * Math.PI * 2.4 + timeSec * 2.35 + strand;
    const env = Math.sqrt(Math.max(0.14, 1 - span * span * 0.78));
    const r = 0.68 * env;
    return [Math.cos(twist) * r, span * 0.88, Math.sin(twist) * r];
  }
  if (phase === 'thinking') {
    // Pulsing neural sphere with dual-harmonic organic surface breath
    const pulse = 0.84 + 0.14 * Math.sin(timeSec * 2.2 + p.phi * 2.5) + 0.06 * Math.cos(timeSec * 1.5 - p.theta);
    return [p.unitX * pulse, p.unitY * pulse, p.unitZ * pulse];
  }
  // Calm resting idle sphere
  const calm = 0.76 + 0.04 * Math.sin(timeSec * 0.9 + p.phi);
  return [p.unitX * calm, p.unitY * calm, p.unitZ * calm];
}

function isResting(): boolean {
  if (typeof document === 'undefined') return false;
  if (document.hidden || document.visibilityState === 'hidden') return true;
  const resting = document.documentElement.dataset.resting;
  return resting !== undefined && resting !== 'false';
}

/**
 * Compact 3D perspective particle orb rendered onto a fixed 36×36 canvas.
 * Smoothly spring-morphs across runtime phases (`thinking`, `working`, `searching`,
 * `streaming`, `idle`), adapts to Light/Dark + FX palette tokens, and pauses
 * immediately when hidden, resting, or reduced-motion is active.
 * Strict CSP safe: zero inline style attributes.
 */
export default function ProgressOrb({ active, phase = 'working', className }: ProgressOrbProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const phaseRef = useRef<ProgressOrbPhase>(phase);
  const activeRef = useRef<boolean>(active);
  phaseRef.current = phase;
  activeRef.current = active;

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    let ctx: CanvasRenderingContext2D | null = null;
    try {
      ctx = canvas.getContext('2d');
    } catch {
      ctx = null;
    }
    if (!ctx) return;
    const context = ctx;

    const particles = createParticles();
    const projected: ProjectedParticle[] = new Array(PARTICLE_COUNT);
    let palette = readOrbPalette();
    let rafId: number | null = null;
    let lastTimestamp = 0;
    let elapsedSec = 0;

    // Seed particles onto the initial phase so the very first frame (including static reduced-motion) looks crisp.
    for (let i = 0; i < PARTICLE_COUNT; i++) {
      const p = particles[i];
      const [tx, ty, tz] = targetForParticle(p, i, phaseRef.current, 0);
      p.x = tx;
      p.y = ty;
      p.z = tz;
    }

    function drawFrame(dtSec: number, animate: boolean) {
      if (animate) {
        elapsedSec += dtSec;
      }
      const currentPhase = phaseRef.current;
      const morphRate = currentPhase === 'working' || currentPhase === 'streaming' ? 7.2 : 5.4;
      const spring = animate ? 1 - Math.exp(-morphRate * dtSec) : 1;
      const yaw = elapsedSec * (currentPhase === 'idle' ? 0.42 : 0.92);
      const pitch = 0.34 + Math.sin(elapsedSec * 0.65) * 0.22;
      const cosY = Math.cos(yaw);
      const sinY = Math.sin(yaw);
      const cosP = Math.cos(pitch);
      const sinP = Math.sin(pitch);

      const cx = CANVAS_SIZE * 0.5;
      const cy = CANVAS_SIZE * 0.5;
      const orbScale = CANVAS_SIZE * 0.36;

      for (let i = 0; i < PARTICLE_COUNT; i++) {
        const p = particles[i];
        const [tx, ty, tz] = targetForParticle(p, i, currentPhase, elapsedSec);
        p.x += (tx - p.x) * spring;
        p.y += (ty - p.y) * spring;
        p.z += (tz - p.z) * spring;

        // Rotate in 3D space (yaw around Y, then gentle pitch around X)
        const rx = p.x * cosY + p.z * sinY;
        const rz1 = -p.x * sinY + p.z * cosY;
        const ry = p.y * cosP - rz1 * sinP;
        const rz = p.y * sinP + rz1 * cosP;

        const persp = FOV / (FOV + rz + 1.35);
        const depthNorm = Math.max(0, Math.min(1, (1.15 - rz) / 2.3));
        projected[i] = {
          sx: cx + rx * orbScale * persp,
          sy: cy + ry * orbScale * persp,
          z: rz,
          radius: (0.62 + depthNorm * 0.95) * p.sizeBias * persp,
          alpha: (palette.dark ? 0.24 : 0.28) + depthNorm * (palette.dark ? 0.72 : 0.66),
          colorSlot: p.colorSlot,
        };
      }

      projected.sort((a, b) => b.z - a.z);

      context.clearRect(0, 0, CANVAS_SIZE, CANVAS_SIZE);

      // Subtle inner core glow
      const [cr, cg, cb] = palette.colors[0];
      const glow = context.createRadialGradient(cx, cy, 1, cx, cy, CANVAS_SIZE * 0.44);
      glow.addColorStop(0, `rgba(${cr}, ${cg}, ${cb}, ${palette.dark ? 0.24 : 0.16})`);
      glow.addColorStop(1, `rgba(${cr}, ${cg}, ${cb}, 0)`);
      context.fillStyle = glow;
      context.beginPath();
      context.arc(cx, cy, CANVAS_SIZE * 0.44, 0, Math.PI * 2);
      context.fill();

      for (let i = 0; i < PARTICLE_COUNT; i++) {
        const pt = projected[i];
        const [r, g, b] = palette.colors[pt.colorSlot];
        context.fillStyle = `rgba(${r}, ${g}, ${b}, ${pt.alpha.toFixed(3)})`;
        context.beginPath();
        context.arc(pt.sx, pt.sy, pt.radius, 0, Math.PI * 2);
        context.fill();
      }
    }

    function stopLoop() {
      if (rafId !== null) {
        window.cancelAnimationFrame(rafId);
        rafId = null;
      }
      lastTimestamp = 0;
    }

    function shouldAnimate(): boolean {
      return activeRef.current && !isResting() && !motionReduced();
    }

    function tick(now: number) {
      if (!shouldAnimate()) {
        stopLoop();
        drawFrame(0, false);
        return;
      }
      const dt = lastTimestamp > 0 ? Math.min(0.05, Math.max(0.001, (now - lastTimestamp) / 1000)) : 0.016;
      lastTimestamp = now;
      drawFrame(dt, true);
      rafId = window.requestAnimationFrame(tick);
    }

    function syncRunning() {
      palette = readOrbPalette();
      if (shouldAnimate()) {
        if (rafId === null) {
          lastTimestamp = 0;
          rafId = window.requestAnimationFrame(tick);
        }
      } else {
        stopLoop();
        drawFrame(0, false);
      }
    }

    const media = typeof window.matchMedia === 'function'
      ? window.matchMedia('(prefers-reduced-motion: reduce)')
      : null;
    const observer = typeof MutationObserver !== 'undefined'
      ? new MutationObserver(syncRunning)
      : null;

    observer?.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['data-resting', 'data-reduced-motion', 'data-theme', 'data-fx-palette'],
    });
    document.addEventListener('visibilitychange', syncRunning);
    window.addEventListener('focus', syncRunning);
    window.addEventListener('blur', syncRunning);
    media?.addEventListener?.('change', syncRunning);

    syncRunning();

    return () => {
      stopLoop();
      observer?.disconnect();
      document.removeEventListener('visibilitychange', syncRunning);
      window.removeEventListener('focus', syncRunning);
      window.removeEventListener('blur', syncRunning);
      media?.removeEventListener?.('change', syncRunning);
    };
  }, [active, phase]);

  return (
    <span
      className={className ? `composer-progress-orb ${className}` : 'composer-progress-orb'}
      data-active={active ? 'true' : 'false'}
      data-phase={phase}
      data-testid="progress-orb"
      aria-hidden="true"
    >
      <canvas
        ref={canvasRef}
        width={CANVAS_SIZE}
        height={CANVAS_SIZE}
        className="progress-orb-canvas"
        aria-hidden="true"
      />
    </span>
  );
}

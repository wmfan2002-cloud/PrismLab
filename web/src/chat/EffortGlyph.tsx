import { Zap } from 'lucide-react';

/**
 * EffortGlyph — a 14×14 four-bar signal glyph for thinking depth.
 *
 * The glyph is purely presentational: geometry lives in SVG attributes and colour/state comes from
 * `data-*` attributes styled in CSS, so it stays compatible with the strict `style-src 'self'` CSP.
 */

export type EffortLevel = 0 | 1 | 2 | 3 | 4 | 'off' | 'auto' | 'native'

const PEAK_TIERS = new Set(['max', 'ultra', 'persistent', 'ultrathink'])

/** Maps a native thinking value to a signal level. Unknown values fall back to the soft native state. */
export function effortLevel(value?: string | null): EffortLevel {
  const key = (value ?? '').trim().toLowerCase()
  if (key === 'auto') return 'auto'
  if (!key || key === 'native' || key === 'default' || key === 'inherit') return 'native'
  if (key === 'off' || key === 'none' || key === 'disabled' || key === 'false') return 'off'
  if (key === 'minimal' || key === 'low' || key === 'min') return 1
  if (key === 'medium' || key === 'mid' || key === 'normal') return 2
  if (key === 'high') return 3
  if (key === 'xhigh' || key === 'max' || key === 'ultra' || key === 'persistent' || key === 'ultrathink') return 4
  return 'native'
}

const BARS = [
  { x: 1, h: 4 },
  { x: 4.5, h: 6.5 },
  { x: 8, h: 9 },
  { x: 11.5, h: 11.5 },
] as const

export function EffortGlyph({ value, className, title }: { value?: string | null; className?: string; title?: string }) {
  const key = (value ?? '').trim().toLowerCase()
  const level = effortLevel(value)
  const isAuto = level === 'auto'
  const isPeak = PEAK_TIERS.has(key)
  const filled = typeof level === 'number' ? level : isAuto ? 2 : 0
  const state = level === 'off' ? 'off' : isAuto ? 'auto' : level === 'native' ? 'native' : 'level'
  return (
    <svg
      className={className ? `effort-glyph ${className}` : 'effort-glyph'}
      width="14"
      height="14"
      viewBox="0 0 14 14"
      data-state={state}
      data-level={filled}
      data-peak={isPeak ? 'true' : undefined}
      data-tier={key || undefined}
      role={title ? 'img' : undefined}
      aria-hidden={title ? undefined : true}
      aria-label={title}
      focusable="false"
    >
      {BARS.map((bar, index) => (
        <rect
          key={bar.x}
          className={index < filled ? 'effort-glyph-bar is-on' : 'effort-glyph-bar'}
          x={bar.x}
          y={13 - bar.h}
          width="2"
          height={bar.h}
          rx="0.8"
        />
      ))}
      {isAuto ? <circle className="effort-glyph-auto-dot" cx="2.5" cy="2.5" r="1.4" /> : null}
      {isPeak ? <path className="effort-glyph-peak-spark" d="M2.5 0.9 L2.95 2.05 L4.1 2.5 L2.95 2.95 L2.5 4.1 L2.05 2.95 L0.9 2.5 L2.05 2.05 Z" /> : null}
      {level === 'off' ? <line className="effort-glyph-slash" x1="1.5" y1="12.5" x2="12.5" y2="1.5" /> : null}
    </svg>
  )
}

/** One bolt for Fast / Priority. Ultrafast layers an outlined second bolt behind it via CSS. */
export function FastBolt({ ultra = false, className }: { ultra?: boolean; className?: string }) {
  if (!ultra) {
    return (
      <Zap
        size={12}
        aria-hidden="true"
        className={className ? `fast-bolt ${className}` : 'fast-bolt'}
      />
    );
  }
  return (
    <span
      aria-hidden="true"
      className={className ? `fast-bolt fast-bolt-ultra ${className}` : 'fast-bolt fast-bolt-ultra'}
    >
      <Zap size={12} className="fast-bolt-back" />
      <Zap size={12} strokeWidth={3.5} className="fast-bolt-front" />
    </span>
  );
}

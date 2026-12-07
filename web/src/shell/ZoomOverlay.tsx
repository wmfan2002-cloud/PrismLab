import { useEffect, useRef, useState, type JSX } from 'react';
import { createPortal } from 'react-dom';
import { ZoomIn, ZoomOut } from 'lucide-react';
import { clampUiZoom } from '../settings/preferences';

const HUD_DURATION_MS = 1400;

/** Transient floating UI zoom pill shown for 1.4s whenever zoom changes after initial mount. */
export function ZoomOverlay({ zoom }: { zoom: number }): JSX.Element | null {
  const normalized = clampUiZoom(zoom);
  const previousZoom = useRef<number>(normalized);
  const [visible, setVisible] = useState(false);
  const [direction, setDirection] = useState<'in' | 'out'>('in');

  useEffect(() => {
    if (previousZoom.current === normalized) return;
    setDirection(normalized < previousZoom.current ? 'out' : 'in');
    previousZoom.current = normalized;
    setVisible(true);
    const timer = window.setTimeout(() => setVisible(false), HUD_DURATION_MS);
    return () => window.clearTimeout(timer);
  }, [normalized]);

  if (!visible || typeof document === 'undefined') return null;
  const percent = Math.round(normalized * 100);
  return createPortal(
    <div className="zoom-overlay" role="status" aria-live="polite">
      {direction === 'out' ? <ZoomOut size={14} strokeWidth={1.75} aria-hidden/> : <ZoomIn size={14} strokeWidth={1.75} aria-hidden/>}
      <span>界面缩放 {percent}%</span>
    </div>,
    document.body,
  );
}

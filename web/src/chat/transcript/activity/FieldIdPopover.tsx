import { useEffect, useId, useRef, useState } from 'react';
import { Check, Copy, Info } from 'lucide-react';

/** Shorten long opaque identifiers into a scannable prefix…suffix token for inline display. */
export function compactFieldId(value: string): string {
  const chars = [...value];
  if (chars.length <= 24) return value;
  const dash = value.indexOf('-');
  const headLen = dash > 0 && dash <= 12 ? dash + 1 : 10;
  return `${chars.slice(0, headLen).join('')}…${chars.slice(-7).join('')}`;
}

/**
 * Compact inline info icon that reveals a technical identifier on hover or click
 * with a one-click copy action — replacing verbose nested disclosure tables.
 */
export default function FieldIdPopover({ label, value }: { label: string; value: string }) {
  const [hovered, setHovered] = useState(false);
  const [pinned, setPinned] = useState(false);
  const [copied, setCopied] = useState(false);
  const rootRef = useRef<HTMLSpanElement | null>(null);
  const leaveTimerRef = useRef<number | null>(null);
  const copyTimerRef = useRef<number | null>(null);
  const cardId = useId();

  const open = hovered || pinned;

  useEffect(() => () => {
    if (leaveTimerRef.current !== null) window.clearTimeout(leaveTimerRef.current);
    if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
  }, []);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      if (rootRef.current && !rootRef.current.contains(event.target as Node)) {
        setPinned(false);
        setHovered(false);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        setPinned(false);
        setHovered(false);
      }
    };
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [open]);

  function handleMouseEnter() {
    if (leaveTimerRef.current !== null) {
      window.clearTimeout(leaveTimerRef.current);
      leaveTimerRef.current = null;
    }
    setHovered(true);
  }

  function handleMouseLeave() {
    if (leaveTimerRef.current !== null) window.clearTimeout(leaveTimerRef.current);
    leaveTimerRef.current = window.setTimeout(() => {
      setHovered(false);
      leaveTimerRef.current = null;
    }, 150);
  }

  async function handleCopy() {
    try {
      await navigator.clipboard?.writeText(value);
      setCopied(true);
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = window.setTimeout(() => {
        setCopied(false);
        copyTimerRef.current = null;
      }, 1600);
    } catch {
      /* Clipboard permission unavailable; code remains selectable. */
    }
  }

  const titleLabel = `${label} ID`;

  return (
    <span
      ref={rootRef}
      className="field-id-popover"
      data-open={open ? 'true' : 'false'}
      onMouseEnter={handleMouseEnter}
      onMouseLeave={handleMouseLeave}
    >
      <button
        type="button"
        className="field-id-trigger"
        aria-label={`查看并复制${titleLabel}`}
        aria-expanded={open}
        aria-controls={open ? cardId : undefined}
        title={`${titleLabel}：${value}`}
        onClick={() => setPinned(prev => !prev)}
      >
        <Info size={13} aria-hidden="true" />
      </button>
      {open && (
        <span id={cardId} className="field-id-card" role="dialog" aria-label={titleLabel}>
          <span className="field-id-card-head">
            <span className="field-id-card-label">{titleLabel}</span>
            <button
              type="button"
              className={`field-id-copy${copied ? ' is-copied' : ''}`}
              aria-label={`复制${titleLabel}`}
              onClick={() => void handleCopy()}
            >
              {copied ? <Check size={12} aria-hidden="true" /> : <Copy size={12} aria-hidden="true" />}
              <span>{copied ? '已复制' : '复制'}</span>
            </button>
          </span>
          <code className="field-id-card-code">{value}</code>
        </span>
      )}
    </span>
  );
}

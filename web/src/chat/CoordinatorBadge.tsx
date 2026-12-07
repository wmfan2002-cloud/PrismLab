import { Crown } from 'lucide-react';
import { Hint } from '../ui';

export type CoordinatorBadgeProps = {
  /** Coordinator display label shown in the hover tooltip. */
  label?: string | null;
  /** Agent runtime label appended inside the tooltip when available. */
  runtimeLabel?: string | null;
  /** Overrides the generated hover/accessible tooltip copy. */
  tooltip?: string;
  /** Compact visual size variant matching topbar, rails, and roster cards. */
  size?: 'xs' | 'sm' | 'md';
  /** Allow keyboard focus when placed outside an interactive control (such as headings or panel titles). */
  focusable?: boolean;
  className?: string;
};

/**
 * Icon-only coordinator ("主控") indicator with a hover tooltip so coordinator roles
 * read cleanly across headers, rails, and team rosters without repetitive text pills.
 */
export default function CoordinatorBadge({
  label,
  runtimeLabel,
  tooltip,
  size = 'sm',
  focusable = false,
  className,
}: CoordinatorBadgeProps) {
  const iconSize = size === 'xs' ? 11 : size === 'md' ? 14 : 12;
  const resolvedTooltip = tooltip?.trim()
    || (label
      ? `主控 · ${label}${runtimeLabel ? `（${runtimeLabel}）` : ''}`
      : '主控');

  return (
    <Hint label={resolvedTooltip} side="top">
      <span
        className={['coordinator-badge', `is-${size}`, className].filter(Boolean).join(' ')}
        role="img"
        aria-label={resolvedTooltip}
        tabIndex={focusable ? 0 : undefined}
      >
        <Crown size={iconSize} strokeWidth={1.75} aria-hidden="true"/>
      </span>
    </Hint>
  );
}

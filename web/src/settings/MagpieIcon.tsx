import type { JSX } from 'react';
import magpieSvg from '../assets/agents/magpie.svg?url&no-inline';
import type { ChannelView } from './types';

type MagpieIconSize = '11' | '12' | '14' | '16' | '18' | '20';

function snapMagpieSize(size: number): MagpieIconSize {
  if (size <= 11) return '11';
  if (size <= 12) return '12';
  if (size <= 14) return '14';
  if (size <= 16) return '16';
  if (size <= 18) return '18';
  return '20';
}

/** Identifies channels targeting a local Magpie gateway. */
export function isMagpieChannel(
  channel: Pick<ChannelView, 'preset_id' | 'provider_label' | 'base_url'>,
): boolean {
  return (
    channel.preset_id === 'magpie-local'
    || /magpie/i.test(channel.provider_label)
    || /127\.0\.0\.1:3425|localhost:3425|\[::1\]:3425/i.test(channel.base_url)
  );
}

/** Official monochrome Magpie bird mark (web/src/assets/agents/magpie.svg), CSP-safe without inline styles. */
export function MagpieIcon({
  size = 16,
  className = '',
}: {
  size?: number;
  className?: string;
}): JSX.Element {
  const bucket = snapMagpieSize(size);
  return (
    <span
      className={`magpie-brand-icon ${className}`.trim()}
      data-brand="magpie"
      data-size={bucket}
      aria-hidden="true"
    >
      <img
        className="magpie-brand-mark"
        src={magpieSvg}
        alt=""
        draggable={false}
        data-monochrome="true"
      />
    </span>
  );
}

export default MagpieIcon;

/**
 * Compact PrismLab brand mark matching the LucideIcon prop contract (`size`, `className`, `aria-hidden`),
 * used exclusively for PrismLab-provided collaboration/Lab tools and process groups containing them.
 */
export default function PrismLabActivityIcon({
  size = 14,
  className,
  'aria-hidden': ariaHidden = true,
}: {
  size?: number;
  className?: string;
  'aria-hidden'?: boolean | 'true' | 'false';
}) {
  const sizeClass = size <= 12 ? 'is-compact' : '';
  return (
    <span
      className={['prism', 'activity-icon-prism', sizeClass, className].filter(Boolean).join(' ')}
      aria-hidden={ariaHidden}
    />
  );
}

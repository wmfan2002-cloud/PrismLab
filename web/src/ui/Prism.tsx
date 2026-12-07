/** Decorative mark for PrismLab's existing brand placements. */
export function Prism({ small = false }: { small?: boolean }) {
  return <span className={small ? 'prism small' : 'prism'} aria-hidden="true" />;
}

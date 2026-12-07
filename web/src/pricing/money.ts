/** The native Usd contract uses nanodollars; decimal strings never pass through a display float. */
function nanodollars(value: string) {
  const [whole, fraction = ''] = value.split('.');
  return BigInt(whole) * 1000000000n + BigInt(fraction.padEnd(9, '0'));
}
export function validUsd(value: string, positive = false): boolean {
  if (value.length > 40 || !/^\d+(?:\.\d{1,9})?$/.test(value)) return false;
  const amount = nanodollars(value);
  return amount < (1n << 128n) && (!positive || amount > 0n);
}
export const nonzeroUsd = (value: string) => /[1-9]/.test(value);
/** Adds already-valid report amounts at the same nanodollar precision as the service. */
export function sumUsd(...values: string[]) {
  const amount = values.reduce((sum, value) => sum + nanodollars(value), 0n);
  const whole = amount / 1000000000n; const fraction = (amount % 1000000000n).toString().padStart(9, '0').replace(/0+$/, '');
  return fraction ? `${whole}.${fraction}` : whole.toString();
}
function groupThousands(whole: string): string {
  return whole.replace(/\B(?=(\d{3})+(?!\d))/g, ',');
}
function roundNanodollars(amount: bigint, decimals: number): { whole: bigint; fraction: string } {
  const unit = 10n ** BigInt(9 - decimals);
  const rounded = (amount + unit / 2n) / unit;
  const scale = 10n ** BigInt(decimals);
  return {
    whole: rounded / scale,
    fraction: (rounded % scale).toString().padStart(decimals, '0'),
  };
}
/**
 * Formats an exact USD decimal string for UI display without floating-point loss:
 * `$0.00` for zero, 2 decimals for `>= $0.01` (`$1.94`), and enough decimals to stay non-zero below `$0.01`
 * (4 decimals down to `$0.0001`, or up to 2 significant digits below `$0.0001`).
 */
export function formatUsd(value: string): string {
  const trimmed = value.trim();
  if (!validUsd(trimmed)) return trimmed ? `$${trimmed}` : '$0.00';
  const amount = nanodollars(trimmed);
  if (amount === 0n) return '$0.00';
  if (amount >= 10_000_000n) {
    const { whole, fraction } = roundNanodollars(amount, 2);
    return `$${groupThousands(whole.toString())}.${fraction}`;
  }
  if (amount >= 100_000n) {
    const { whole, fraction } = roundNanodollars(amount, 4);
    return `$${groupThousands(whole.toString())}.${fraction}`;
  }
  const padded = amount.toString().padStart(9, '0');
  const firstNonZero = padded.search(/[1-9]/);
  const decimals = Math.min(9, firstNonZero + 2);
  const { whole, fraction } = roundNanodollars(amount, decimals);
  return `$${groupThousands(whole.toString())}.${fraction.replace(/0+$/, '')}`;
}

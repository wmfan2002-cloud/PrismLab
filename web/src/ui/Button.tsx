import type { ButtonHTMLAttributes, ReactNode, Ref } from 'react';
import { LoaderCircle } from 'lucide-react';
import { Button as PrimitiveButton } from '../components/ui/button';
import { Hint } from './Hint';

export type ButtonVariant = 'primary' | 'secondary' | 'quiet' | 'danger' | 'danger-quiet';
type NativeButton = Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'type'> & { type?: 'button' | 'submit' | 'reset' };

function classes(...items: (string | false | null | undefined)[]) { return items.filter(Boolean).join(' '); }

/**
 * The one button style. `busy` shows a spinner in place of the icon and marks the button `aria-busy`; it does not
 * disable it — callers keep their own guard so a busy button still explains itself. `type` defaults to "button".
 */
export function Button({ variant = 'secondary', size = 'md', icon, busy = false, className, type = 'button', children, ...props }: NativeButton & {
  variant?: ButtonVariant; size?: 'sm' | 'md'; icon?: ReactNode; busy?: boolean;
}) {
  const look = variant === 'danger-quiet' ? 'quiet danger-text' : variant;
  const primitive = { primary: 'default', secondary: 'outline', quiet: 'ghost', danger: 'destructive', 'danger-quiet': 'destructive-ghost' } as const;
  return <PrimitiveButton type={type} variant={primitive[variant]} size={size === 'sm' ? 'sm' : 'default'} className={classes('button', look, size === 'sm' && 'small', className)} aria-busy={busy || undefined} {...props}>
    {busy ? <LoaderCircle size={size === 'sm' ? 14 : 16} className="spin" aria-hidden/> : icon}{children}
  </PrimitiveButton>;
}

/**
 * The name remains available to assistive technology; hover and keyboard focus reveal the themed hint. 36px by
 * default, 32px with `size="sm"` (toolbars), 24px with `size="xs"` (inline controls).
 * `aria-pressed`/`aria-expanded` render the selected state.
 */
export function IconButton({ label, icon, busy = false, size = 'md', title, className, type = 'button', ...props }: Omit<NativeButton, 'children' | 'aria-label'> & { label: string; icon: ReactNode; busy?: boolean; size?: 'xs' | 'sm' | 'md'; ref?: Ref<HTMLButtonElement> }) {
  return <Hint label={title ?? label}><button type={type} className={classes('icon-button', size === 'sm' && 'small', size === 'xs' && 'xsmall', className)} aria-label={label} aria-busy={busy || undefined} {...props}>{busy ? <LoaderCircle size={size === 'xs' ? 14 : 16} className="spin" aria-hidden/> : icon}</button></Hint>;
}

/** Inline, link-styled action inside text, notices and lists. */
export function TextButton({ className, type = 'button', ...props }: NativeButton) {
  return <button type={type} className={classes('text-button', className)} {...props}/>;
}

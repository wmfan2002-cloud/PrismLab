import type { ReactNode } from 'react';
import { AlertCircle, CheckCircle2, Info, TriangleAlert } from 'lucide-react';
import { ErrorDetail } from './ErrorDetail';

export type Tone = 'info' | 'success' | 'warning' | 'error';
const ICON = { info: Info, success: CheckCircle2, warning: TriangleAlert, error: AlertCircle } as const;

/**
 * Block message inside a page or dialog: optional title, body, and an optional trailing `action` (the next step, e.g.
 * a 重试 TextButton) kept on the same line on wide screens. `icon={false}` drops the tone icon (e.g. a one-line hint).
 * `role` is left to the caller: "alert" only for errors that need announcing.
 * Error copy: one sentence says what happened and what to do ("保存失败，请重试。"). Raw text (codes, English
 * messages, JSON, paths) goes in `detail` — pass `errorDetail(error)` — and stays behind a collapsed 「详情」.
 */
export function Notice({ tone = 'info', title, icon = true, compact = false, role, className, action, detail, children }: {
  tone?: Tone; title?: ReactNode; icon?: boolean | ReactNode; compact?: boolean; role?: 'alert' | 'status'; className?: string; action?: ReactNode; detail?: string | null; children?: ReactNode;
}) {
  const Icon = ICON[tone];
  const glyph = icon === true ? <Icon size={16} aria-hidden/> : icon || null;
  return <div className={['notice', tone, compact && 'compact', className].filter(Boolean).join(' ')} role={role}>
    {glyph}<div>{title && <strong>{title}</strong>}{children}<ErrorDetail text={detail} summary={typeof children === 'string' ? children : undefined}/></div>{action && <span className="notice-actions">{action}</span>}
  </div>;
}

/**
 * One-line banner for the chat dock and page tops: icon, message, and trailing actions that stay on the same line
 * on wide screens. Used for setup prompts, read failures and authorization reminders.
 */
export function Callout({ tone = 'info', icon, actions, role, label, className, children }: {
  tone?: Tone | 'accent'; icon?: ReactNode; actions?: ReactNode; role?: 'alert' | 'status'; label?: string; className?: string; children: ReactNode;
}) {
  return <div className={['callout', tone, className].filter(Boolean).join(' ')} role={role ?? (label ? 'region' : undefined)} aria-label={label}>
    {icon}<span className="callout-text">{children}</span>{actions && <span className="callout-actions">{actions}</span>}
  </div>;
}

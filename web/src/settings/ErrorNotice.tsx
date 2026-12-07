import type { ReactNode } from 'react';
import { Notice, type Tone } from '../ui';
import TechnicalDetails from '../chat/TechnicalDetails';

/** A failure as callers keep it: the raw message string, or an error object such as ApiError. */
export type RawError = string | { code?: string; message?: string } | null | undefined;

/** Raw message and code of a failure, for the collapsed 「详情」 only — never for the visible sentence. */
export function rawError(error: RawError): { message: string; code: string } {
  if (!error) return { message: '', code: '' };
  if (typeof error === 'string') return { message: error.trim(), code: '' };
  return { message: (error.message ?? '').trim(), code: (error.code ?? '').trim() };
}

/**
 * Error or warning notice (COMMON §3.5): `summary` is one plain sentence saying what happened and what to do
 * ("保存失败，请重试。"). The raw error (code, English text, JSON, paths) stays in a collapsed 「详情」 whose copy button
 * is announced as 复制错误. Same layout props as Notice, so a call site swaps over without changing its look.
 */
export function ErrorNotice({ tone = 'error', title, summary, detail, compact = false, icon, role, className, action, children }: {
  tone?: Tone;
  title?: ReactNode;
  summary?: ReactNode;
  detail?: RawError;
  compact?: boolean;
  icon?: boolean | ReactNode;
  role?: 'alert' | 'status';
  className?: string;
  action?: ReactNode;
  children?: ReactNode;
}) {
  const { message, code } = rawError(detail);
  const visible = typeof summary === 'string' ? summary.trim() : '';
  const values = message && message !== visible ? { 错误: message, 错误码: code || undefined } : {};
  return <Notice tone={tone} title={title} icon={icon} compact={compact} role={role} className={className} action={action}>
    {summary}{children}
    <TechnicalDetails label="详情" values={values}/>
  </Notice>;
}

export default ErrorNotice;

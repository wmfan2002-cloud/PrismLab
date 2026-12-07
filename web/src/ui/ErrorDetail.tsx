import { useEffect, useRef, useState } from 'react';
import { Check, Copy } from 'lucide-react';
import { TextButton } from './Button';

/**
 * The raw text behind an error (message, plus code and HTTP status for service errors such as `ApiError`), for
 * 「详情」 and 「复制错误」. Screens show a one-sentence summary of what happened and what to do; this text never goes
 * in that sentence.
 */
export function errorDetail(error: unknown): string {
  if (error === null || error === undefined) return '';
  if (error instanceof Error) {
    const { code, status } = error as Error & { code?: unknown; status?: unknown };
    const meta = [
      typeof code === 'string' && code && `code: ${code}`,
      typeof status === 'number' && status > 0 && `HTTP ${status}`,
    ].filter(Boolean).join(' · ');
    return [error.message || error.name, meta].filter(Boolean).join('\n');
  }
  if (typeof error === 'string') return error;
  try { return JSON.stringify(error) ?? String(error); } catch { return String(error); }
}

type CopyState = 'idle' | 'copied' | 'failed';

/** 「复制错误」: copies the raw error text; the label confirms the result for a moment. */
export function CopyErrorButton({ text, className }: { text: string; className?: string }) {
  const [state, setState] = useState<CopyState>('idle');
  const timer = useRef(0);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  function settle(next: CopyState) {
    setState(next);
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setState('idle'), 1800);
  }
  function copy() {
    if (!navigator.clipboard) { settle('failed'); return; }
    navigator.clipboard.writeText(text).then(() => settle('copied'), () => settle('failed'));
  }
  return <TextButton className={['error-notice-copy', className].filter(Boolean).join(' ')} onClick={copy}>
    {state === 'copied' ? <Check size={14} strokeWidth={1.75} aria-hidden/> : <Copy size={14} strokeWidth={1.75} aria-hidden/>}
    <span aria-live="polite">{state === 'copied' ? '已复制' : state === 'failed' ? '复制失败' : '复制错误'}</span>
  </TextButton>;
}

/**
 * Collapsed 「详情」 under an error sentence: the raw text in a scrollable block and 「复制错误」. Renders nothing when
 * there is no raw text, or when it says the same as the sentence above it (`summary`).
 */
export function ErrorDetail({ text, summary, className }: { text?: string | null; summary?: string; className?: string }) {
  const raw = text?.trim() ?? '';
  if (!raw || raw === summary?.trim()) return null;
  return <details className={['error-notice-detail', className].filter(Boolean).join(' ')}>
    <summary>详情</summary>
    <pre className="error-notice-raw">{raw}</pre>
    <CopyErrorButton text={raw}/>
  </details>;
}

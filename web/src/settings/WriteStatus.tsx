import type { ReactNode } from 'react';
import { Button } from '../ui';
import { ErrorNotice } from './ErrorNotice';
import type { WriteState } from './useWrite';

/** Local sentences for the commonest definite failures when the call site passes no `summary`. */
const FAILED: Record<string, string> = { version_conflict: '内容已在别处更新，请刷新后重试。', busy: '服务正忙，请稍后重试。' };

/**
 * The outcome line of one command: a definite failure (with optional guidance), or an unknown result that may only be
 * reconciled or retried unchanged. `summary` is the one local sentence of a definite failure; the raw message stays in
 * the collapsed 「详情」. `hint` adds the next step, e.g. a button. `retry={false}` (provider checks) offers only the
 * read-only reconciliation, never a re-submission.
 */
export function WriteStatus({ write, hint, summary, retry = true }: { write: WriteState; hint?: ReactNode; summary?: string; retry?: boolean }) {
  if (write.uncertain) return <ErrorNotice tone="warning" role="alert" title="提交结果尚未确认" summary={retry ? '核对结果或原样重试，都不会重复执行。' : '只会按原命令读取已记录的状态，不会重新发送。'} detail={write.error}>
    {write.note && <p>{write.note}</p>}
    <div className="button-row settings-inline-actions">
      <Button size="sm" busy={write.busy} disabled={write.busy} onClick={() => void write.reconcile()}>核对结果</Button>
      {retry && <Button size="sm" variant="quiet" disabled={write.busy} onClick={() => void write.retry()}>重试同一请求</Button>}
      {write.missing && <Button size="sm" variant="danger-quiet" disabled={write.busy} onClick={write.abandon}>放弃此请求</Button>}
    </div>
  </ErrorNotice>;
  if (!write.error) return null;
  return <ErrorNotice tone="error" role="alert" summary={summary ?? FAILED[write.error.code] ?? '操作没有完成，请重试。'} detail={write.error}>{hint}</ErrorNotice>;
}

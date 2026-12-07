import type { ReactNode } from 'react';
import { AlertCircle, LoaderCircle } from 'lucide-react';
import { Button } from './Button';
import { ErrorDetail } from './ErrorDetail';

export type EmptyStateMedia = 'plain' | 'stacked';
export type EmptyStateSize = 'compact' | 'default' | 'hero';

/*
 * Copy for the three boundary states (one tone everywhere, no exclamation marks, no bare "失败"):
 * - Empty: the title names what is not here yet ("还没有任务"); the body says when it will appear or what to do
 *   ("派工后，执行者的任务会出现在这里。"); at most one action.
 * - Loading: 正在 + verb + object + "…" ("正在读取任务…"); for content of a known shape prefer <Skeleton>.
 * - Error: the title says what did not finish ("任务列表没有载入"); the body gives the cause in plain words; the action
 *   is the next step, usually 重试 — pass `onRetry` to get the standard button.
 */

/** Centered empty state: optional icon (stacked ghost-card tile by default), title, explanation and one action.
 * `role="status"` suits results that change while the user types (a search with no match). */
export function EmptyState({ icon, title, children, action, compact = false, headingLevel = 3, media, size, role }: {
  icon?: ReactNode;
  title?: string;
  children?: ReactNode;
  action?: ReactNode;
  compact?: boolean;
  headingLevel?: 2 | 3;
  media?: EmptyStateMedia;
  size?: EmptyStateSize;
  role?: 'status';
}) {
  const Heading = headingLevel === 2 ? 'h2' : 'h3';
  const resolvedSize: EmptyStateSize = size ?? (compact ? 'compact' : 'default');
  const resolvedMedia: EmptyStateMedia = media ?? 'stacked';
  const className = resolvedSize === 'compact' ? 'empty-state compact' : 'empty-state';
  return (
    <div className={className} data-size={resolvedSize} role={role}>
      {icon && (
        <span
          className="empty-state-icon empty-state-media"
          data-media={resolvedMedia}
          data-size={resolvedSize}
          aria-hidden="true"
        >
          {icon}
        </span>
      )}
      {title && <Heading>{title}</Heading>}
      {children && <p>{children}</p>}
      {action}
    </div>
  );
}

/**
 * A section that could not load: the empty-state layout announced as an alert. `children` is the cause in plain
 * words, `action` the next step; `onRetry` renders the standard secondary 重试 button when no custom action is given.
 * Raw error text goes in `detail` (collapsed 「详情」), never in `title` or `children`.
 */
export function ErrorState({ title, children, action, onRetry, retryLabel = '重试', compact = false, headingLevel = 3, detail }: {
  title: string; children?: ReactNode; action?: ReactNode; onRetry?: () => void; retryLabel?: string; compact?: boolean; headingLevel?: 2 | 3; detail?: string | null;
}) {
  const Heading = headingLevel === 2 ? 'h2' : 'h3';
  const next = action ?? (onRetry ? <Button size="sm" onClick={onRetry}>{retryLabel}</Button> : null);
  return <div className={compact ? 'empty-state error compact' : 'empty-state error'} role="alert"><span className="empty-state-icon" aria-hidden><AlertCircle/></span><Heading>{title}</Heading>{children && <p>{children}</p>}{next}<ErrorDetail text={detail} summary={typeof children === 'string' ? children : title}/></div>;
}

/** Inline "正在…" line with a spinner; announced politely. */
export function InlineLoading({ children }: { children: ReactNode }) {
  return <p className="inline-loading" role="status"><LoaderCircle size={16} className="spin" aria-hidden/>{children}</p>;
}

/** Placeholder bars while content of a known shape loads; the label is for screen readers only. */
export function Skeleton({ label, lines = 3 }: { label: string; lines?: number }) {
  return <div className="skeleton" role="status">{Array.from({ length: lines }, (_, index) => <span key={index} aria-hidden/>)}<span className="sr-only">{label}</span></div>;
}

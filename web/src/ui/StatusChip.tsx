import type { ReactNode } from 'react';
import type { TaskStatus } from '../api';

/** Chip tones. Every chip carries its own text; colour is never the only signal. */
export type ChipTone = 'neutral' | 'teal' | 'amber' | 'blue' | 'green' | 'red' | 'muted';

export const STATUS: Record<TaskStatus, { label: string; tone: ChipTone }> = {
  awaiting_authorization: { label: '待批准', tone: 'amber' },
  pending_execution: { label: '待执行', tone: 'neutral' },
  running: { label: '执行中', tone: 'teal' },
  awaiting_review: { label: '待验收', tone: 'blue' },
  completed: { label: '已完成', tone: 'green' },
  needs_attention: { label: '待核对', tone: 'amber' },
  paused: { label: '已暂停', tone: 'neutral' },
  cancelled: { label: '已取消', tone: 'muted' },
};

/** Rounded state chip with an optional leading dot. */
export function StatusChip({ tone = 'neutral', dot = false, title, children }: { tone?: ChipTone; dot?: boolean; title?: string; children: ReactNode }) {
  return <span className={`status-badge ${tone}`} title={title}>{dot && <span aria-hidden/>}{children}</span>;
}

/** Authoritative task status. */
export function StatusBadge({ status }: { status: TaskStatus }) {
  const item = STATUS[status];
  return <StatusChip tone={item.tone} dot>{item.label}</StatusChip>;
}

/** Quiet rectangular tag for secondary facts ("当前要求", "内置起点 · v2"). */
export function Tag({ tone, children }: { tone?: 'available'; children: ReactNode }) {
  return <span className={tone ? `subtle-label ${tone}` : 'subtle-label'}>{children}</span>;
}

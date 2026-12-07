import { Clock3 } from 'lucide-react';
import type { TurnState } from './feed/types';
import { useNow } from './transcript/context';
import { formatDuration } from './transcript/presentation';
import { quietDuration } from './runtimeActivity';

/** Read-only feedback. The age sits outside the live region and no timer dispatches a command. */
export default function RuntimeActivityNotice({ state, lastActivityAt, enabled = true }: {
  state: TurnState | null | undefined; lastActivityAt: number | null | undefined; enabled?: boolean;
}) {
  const now = useNow(enabled && state === 'running' && lastActivityAt != null);
  const duration = enabled ? quietDuration(state, lastActivityAt, now) : null;
  if (duration === null) return null;
  return <span className="runtime-activity-notice"><Clock3 size={14} aria-hidden/><span><span role="status">暂未收到新的输出或工具进展</span><span className="runtime-quiet-duration"> · 已 {formatDuration(duration)}</span></span></span>;
}

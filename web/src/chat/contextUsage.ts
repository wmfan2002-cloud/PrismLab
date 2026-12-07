import type { ContextReading, TurnView } from './feed/types';
import { latestTurn, type FeedState } from './feed/feedStore';

/**
 * The newest context reading of the latest accepted turn's Lab session. A new session (restart, new coordinator
 * session) never shows the previous session's reading; turns from older servers without `session_id` match each other.
 */
export function latestContext(state: FeedState, accept: (turn: TurnView) => boolean): ContextReading | null {
  const latest = latestTurn(state, accept);
  if (!latest) return null;
  return latestTurn(state, turn => accept(turn) && !!turn.context && turn.session_id === latest.session_id)?.context ?? null;
}

/** Only with both numbers reported; never against a guessed window. */
export function contextPercent(reading: ContextReading) {
  return reading.used_tokens !== null && reading.window_tokens ? Math.round(reading.used_tokens / reading.window_tokens * 100) : null;
}

export function compactTokens(count: number) {
  if (count < 1000) return String(count);
  if (count < 999_500) return `${(count / 1000).toFixed(count < 99_950 ? 1 : 0)}k`;
  return `${(count / 1e6).toFixed(1)}M`;
}

const full = (count: number) => count.toLocaleString('en-US');
const time = (ms: number) => new Date(ms).toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' });

export function contextLabel(reading: ContextReading) {
  const percent = contextPercent(reading);
  if (percent !== null) return `上下文 ${percent}%`;
  if (reading.used_tokens !== null) return `上下文 ${compactTokens(reading.used_tokens)}`;
  return '上下文 待更新';
}

export function contextTitle(reading: ContextReading) {
  const { used_tokens: used, window_tokens: window } = reading;
  if (used === null) return '上下文刚压缩，下次回复后更新。';
  const percent = contextPercent(reading);
  if (percent === null || !window) return `上下文已用 ${full(used)} tokens（未报告窗口）。`;
  const at = reading.observed_at_ms !== null ? time(reading.observed_at_ms) : null;
  return `上下文已用 ${full(used)} / ${full(window)} tokens（${percent}%）${percent >= 90 ? '，接近上限' : ''}${at ? `，${at} 更新` : ''}。`;
}

/** One fact line for an executor run. */
export function contextFact(reading: ContextReading | null) {
  if (!reading) return '尚无原生读数';
  const { used_tokens: used, window_tokens: window } = reading;
  if (used === null) return '压缩后待更新';
  const percent = contextPercent(reading);
  if (percent === null || !window) return `${full(used)} tokens（未报告窗口）`;
  return `${full(used)} / ${full(window)} tokens（${percent}%）`;
}

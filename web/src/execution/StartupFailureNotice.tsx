import ErrorNotice from '../settings/ErrorNotice';
import type { TurnError } from '../chat/feed/types';
import { startupFailureTitle, type SessionStartupFailure } from './startupFailure';

/** What the user can do next, by failure category; the raw native reason stays in 「详情」. */
const NEXT_STEP: Record<string, string> = {
  auth_required: '请在该 Agent 中重新登录后重试。',
  model_unavailable: '请核对模型与渠道配置后重试。',
  quota_exceeded: '请核对额度或计费后重试。',
  rate_limited: '请稍后重试。',
  upstream_transient: '请稍后重试。',
};

function errorDetail(failure: SessionStartupFailure, error: TurnError | null | undefined): { message: string; code: string } {
  if (!error) return { message: '未记录更多原因。', code: failure.code };
  const local = error.source === 'local';
  return {
    message: error.message ? `${error.message}${error.truncated ? '（已截断，仅保留开头）' : ''}` : local ? 'Lab未提供更多诊断内容。' : '原生未提供更多原因。',
    code: error.code !== failure.code ? `${failure.code} · ${error.code}` : failure.code,
  };
}

/** Show the stored launch reason beside its Session/Run facts, without creating a turn or changing its state. */
export default function StartupFailureNotice({ failure }: { failure: SessionStartupFailure | null | undefined }) {
  if (!failure) return null;
  const error = failure.error;
  return <ErrorNotice
    key={failure.attempt_id}
    tone="error"
    compact
    title={startupFailureTitle(failure)}
    summary={NEXT_STEP[error?.category ?? ''] ?? '请查看详情后重试。'}
    detail={errorDetail(failure, error)}
    className="startup-failure-notice"
  />;
}

import type {
  NativeQuotaBucket,
  NativeQuotaSource,
  NativeQuotaStatus,
  NativeQuotaWindow,
} from './quotaTypes';

export type NativeQuotaWarnTier = 'mid' | 'high';

export interface NativeQuotaSourcePresentation {
  label: string;
  detailLabel: string;
  runtime: 'claude' | 'codex' | null;
}

export const CLAUDE_QUOTA_WINDOWS: Record<string, string> = {
  five_hour: '5 小时窗口',
  seven_day: '7 天窗口',
  seven_day_opus: 'Opus 7 天窗口',
  seven_day_sonnet: 'Sonnet 7 天窗口',
  overage: '额外用量',
};

export const QUOTA_STATUS_LABELS: Record<NativeQuotaStatus, string> = {
  allowed: '原生允许',
  allowed_warning: '额度警告',
  rejected: '原生拒绝',
};

export const QUOTA_STATUS_DETAIL_LABELS: Record<NativeQuotaStatus, string> = {
  allowed: '原生允许',
  allowed_warning: '原生允许 · 额度警告',
  rejected: '原生拒绝',
};

const MINUTE_MS = 60_000;
const HOUR_MINUTES = 60;
const DAY_MINUTES = 24 * 60;

/**
 * Parses a natively reported utilization value strictly into a 0..100 percentage.
 * Returns `null` for empty, whitespace-only, non-finite, or out-of-range inputs so
 * missing facts are never silently reported as `0%`.
 */
export function quotaPercent(
  rawValue: string | number | null | undefined,
  scale: 'percent' | 'fraction' = 'percent',
): number | null {
  if (rawValue === null || rawValue === undefined) return null;
  let numeric: number;
  if (typeof rawValue === 'string') {
    const trimmed = rawValue.trim();
    if (trimmed === '') return null;
    numeric = Number(trimmed);
  } else {
    numeric = rawValue;
  }
  if (!Number.isFinite(numeric)) return null;
  const scaled = numeric * (scale === 'fraction' ? 100 : 1);
  return Number.isFinite(scaled) && scaled >= 0 && scaled <= 100 ? scaled : null;
}

/** Extracts a strictly validated 0..100 used percentage from a natively reported window. */
export function extractWindowUsedPercent(
  window: NativeQuotaWindow | null | undefined,
): number | null {
  if (!window) return null;
  if (window.utilization) {
    return quotaPercent(window.utilization.value, window.utilization.scale);
  }
  const compat = window as NativeQuotaWindow & {
    used_percent?: number | null;
    remaining_percent?: number | null;
  };
  if (
    typeof compat.used_percent === 'number' &&
    Number.isFinite(compat.used_percent) &&
    compat.used_percent >= 0 &&
    compat.used_percent <= 100
  ) {
    return compat.used_percent;
  }
  if (
    typeof compat.remaining_percent === 'number' &&
    Number.isFinite(compat.remaining_percent) &&
    compat.remaining_percent >= 0 &&
    compat.remaining_percent <= 100
  ) {
    return 100 - compat.remaining_percent;
  }
  return null;
}

export function resolveQuotaWarnTier(
  usedPercent: number | null,
  status: NativeQuotaStatus | null,
): NativeQuotaWarnTier | undefined {
  if (status === 'rejected' || (usedPercent !== null && usedPercent >= 90)) return 'high';
  if (status === 'allowed_warning' || (usedPercent !== null && usedPercent >= 75)) return 'mid';
  return undefined;
}

export function formatQuotaStatusLabel(
  status: NativeQuotaStatus,
  variant: 'compact' | 'detail' = 'compact',
): string {
  return variant === 'detail' ? QUOTA_STATUS_DETAIL_LABELS[status] : QUOTA_STATUS_LABELS[status];
}

export function formatQuotaBucketTitle(
  bucket: NativeQuotaBucket,
  source: NativeQuotaSource,
  fallback = '额度窗口',
): string {
  if (source === 'claude_rate_limit_event' && bucket.bucket_id) {
    return CLAUDE_QUOTA_WINDOWS[bucket.bucket_id] ?? bucket.bucket_id;
  }
  return bucket.limit_name ?? bucket.bucket_id ?? fallback;
}

export function describeQuotaSource(source: NativeQuotaSource): NativeQuotaSourcePresentation {
  if (source === 'claude_rate_limit_event') {
    return { label: 'Claude Code', detailLabel: 'Claude Code 原生会话', runtime: 'claude' };
  }
  if (source === 'codex_rate_limits') {
    return { label: 'Codex', detailLabel: 'Codex 原生连接', runtime: 'codex' };
  }
  return { label: '原生额度', detailLabel: '原生额度报告', runtime: null };
}

export function formatQuotaPercent(
  value: number,
  style: 'compact' | 'prose' = 'compact',
): string {
  if (value > 0 && value < 0.01) return style === 'prose' ? '低于 0.01%' : '<0.01%';
  if (value < 100 && value > 99.99) return style === 'prose' ? '接近 100%' : '>99.99%';
  return `${value.toLocaleString(style === 'prose' ? undefined : 'en-US', {
    maximumFractionDigits: 2,
  })}%`;
}

export function formatQuotaUsedLabel(
  window: NativeQuotaWindow | null | undefined,
  style: 'compact' | 'prose' = 'prose',
): string {
  const value = extractWindowUsedPercent(window);
  if (value === null) return '尚未报告';
  return formatQuotaPercent(value, style);
}

/** Formats a human-readable Chinese countdown strictly from a natively reported `reset_at_ms`. */
export function formatQuotaResetLabel(
  resetAtMs: number | null,
  nowMs: number = Date.now(),
): string | null {
  if (resetAtMs === null || !Number.isFinite(resetAtMs)) return null;
  const diffMs = resetAtMs - nowMs;
  if (diffMs <= 0) return '已到重置时间';
  if (diffMs < MINUTE_MS) return '即将重置';

  const totalMinutes = Math.floor(diffMs / MINUTE_MS);
  if (totalMinutes < HOUR_MINUTES) {
    return `${totalMinutes} 分钟后重置`;
  }
  if (totalMinutes < DAY_MINUTES) {
    const hours = Math.floor(totalMinutes / HOUR_MINUTES);
    const minutes = totalMinutes % HOUR_MINUTES;
    return minutes > 0 ? `${hours} 小时 ${minutes} 分后重置` : `${hours} 小时后重置`;
  }
  const days = Math.floor(totalMinutes / DAY_MINUTES);
  const hours = Math.floor((totalMinutes % DAY_MINUTES) / HOUR_MINUTES);
  return hours > 0 ? `${days} 天 ${hours} 小时后重置` : `${days} 天后重置`;
}

export function formatQuotaDuration(
  minutes: number | null,
  options: { allowDays?: boolean; requirePositive?: boolean } = {},
): string | null {
  const { allowDays = true, requirePositive = true } = options;
  if (minutes === null || !Number.isFinite(minutes)) return null;
  if (requirePositive && minutes <= 0) return null;
  if (allowDays && minutes > 0 && minutes % DAY_MINUTES === 0) {
    return `${minutes / DAY_MINUTES} 天`;
  }
  if (minutes > 0 && minutes % HOUR_MINUTES === 0) {
    return `${minutes / HOUR_MINUTES} 小时`;
  }
  return `${minutes} 分钟`;
}

export function formatQuotaLocalTimestamp(ms: number | null): string | null {
  if (ms === null || !Number.isFinite(ms)) return null;
  return new Date(ms).toLocaleString();
}

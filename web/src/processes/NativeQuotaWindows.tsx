import { useCallback, useEffect, useRef, useState } from 'react';
import { RefreshCw } from 'lucide-react';
import { ApiError, asApiError, type ApiClient, type ApiError as ApiFailure } from '../api';
import { usePushDrivenRefresh } from '../events/serviceEventStream';
import { IconButton, InlineLoading, Notice } from '../ui';
import { ErrorNotice } from '../settings/ErrorNotice';
import { useLabActivity } from '../labActivity';
import { useLatest } from '../chat/useCommand';
import {
  describeQuotaSource,
  extractWindowUsedPercent,
  formatQuotaBucketTitle,
  formatQuotaDuration,
  formatQuotaLocalTimestamp,
  formatQuotaStatusLabel,
  formatQuotaUsedLabel,
} from './quotaFacts';
import type { ProcessResourceScope } from './types';
import type { NativeQuotaAttempt, NativeQuotaBucket, NativeQuotaSource, NativeQuotaView, NativeQuotaWindow } from './quotaTypes';

const OUTDATED_SERVICE = '本地服务版本较旧，请打开最新启动链接。';
function sameScope(left: ProcessResourceScope, right: ProcessResourceScope) {
  return left.kind === right.kind && (left.kind !== 'run' || right.kind === 'run' && left.task_id === right.task_id && left.run_id === right.run_id);
}
function time(ms: number | null) { return formatQuotaLocalTimestamp(ms) ?? '尚未报告'; }
function Window({ window, label, current }: { window: NativeQuotaWindow; label: string; current: boolean }) {
  const value = extractWindowUsedPercent(window);
  const usedText = formatQuotaUsedLabel(window, 'prose');
  const span = formatQuotaDuration(window.duration_minutes, { allowDays: false, requirePositive: false });
  const due = window.reset_at_ms !== null && window.reset_at_ms <= Date.now();
  const newerReport = due && window.observed_at_ms !== null && window.observed_at_ms >= window.reset_at_ms!;
  return <div className="native-quota-window">
    <div className="native-quota-window-title"><span>{label}{span && ` · ${span}`}</span><strong>已用 {usedText}</strong></div>
    {value !== null && <div className="native-quota-meter" role="meter" aria-label={`${label}已用比例`} aria-valuemin={0} aria-valuemax={100} aria-valuenow={value} aria-valuetext={usedText}>
      <svg className="native-quota-meter-bar" viewBox="0 0 100 4" preserveAspectRatio="none" width="100%" height="4" aria-hidden="true" focusable="false">
        <rect className="native-quota-meter-fill" x="0" y="0" width={value} height="4"/>
      </svg>
    </div>}
    {window.status && <p className="native-quota-status" data-status={window.status}>{formatQuotaStatusLabel(window.status, 'detail')}{!current && ' · 上次报告'}</p>}
    <p className="native-quota-note">重置时点 · {time(window.reset_at_ms)}</p>
    {due && <p className="native-quota-note">{window.reset_retired_at_ms != null ? '已到重置时间 · 不再提醒' : newerReport ? '已到重置时间 · 已有新报告' : '已到重置时间，等待新报告。'}{window.reset_notice && ' · 已提醒'}</p>}
    <p className="native-quota-note">{current ? '观测' : '上次观测'} · {time(window.observed_at_ms)}</p>
  </div>;
}
function Bucket({ bucket, source, current }: { bucket: NativeQuotaBucket; source: NativeQuotaSource; current: boolean }) {
  const overage = bucket.overage;
  const included = source === 'claude_rate_limit_event' && bucket.bucket_id !== 'overage';
  return <div className="native-quota-bucket">
    <h5>{formatQuotaBucketTitle(bucket, source, '未标明的额度桶')}</h5>
    {bucket.primary?.status === 'rejected' && overage?.window.status && overage.window.status !== 'rejected'
      && <p className="native-quota-status">{included ? '套餐窗口受限' : '此窗口受限'} · 额外用量{formatQuotaStatusLabel(overage.window.status, 'detail')}</p>}
    {bucket.primary && <Window window={bucket.primary} label={source === 'codex_rate_limits' ? '主窗口' : included ? '套餐窗口' : '当前窗口'} current={current}/>}
    {bucket.secondary && <Window window={bucket.secondary} label="次窗口" current={current}/>}
    {overage && <><Window window={overage.window} label="额外用量" current={current}/>{overage.in_use !== null && <p className="native-quota-note">{current ? '原生报告' : '上次原生报告'}{overage.in_use ? '正在使用额外用量' : '未使用额外用量'}</p>}</>}
    {!bucket.primary && !bucket.secondary && !overage && <p className="native-quota-note">窗口数值尚未报告。</p>}
    {bucket.spend_control_reached !== null && <p className="native-quota-status">原生消费控制 · {bucket.spend_control_reached ? '已达到' : '未达到'}</p>}
    <details className="native-quota-facts"><summary>原生字段</summary><dl>
      <div><dt>额度桶 ID</dt><dd>{bucket.bucket_id ?? '尚未报告'}</dd></div>
      {bucket.model_alias && <div><dt>额度模型别名</dt><dd>{bucket.model_alias}</dd></div>}
      {bucket.plan_type && <div><dt>原生计划类别</dt><dd>{bucket.plan_type}</dd></div>}
      {bucket.reached_type && <div><dt>原生限制类别</dt><dd>{bucket.reached_type}</dd></div>}
      {bucket.surpassed_threshold !== null && <div><dt>触发阈值原值</dt><dd>{bucket.surpassed_threshold}</dd></div>}
      {overage?.disabled_reason && <div><dt>额外用量停用原因</dt><dd>{overage.disabled_reason}</dd></div>}
      {bucket.credits && <>
        <div><dt>有 credits</dt><dd>{bucket.credits.has_credits === null ? '尚未报告' : bucket.credits.has_credits ? '是' : '否'}</dd></div>
        <div><dt>credits 不限</dt><dd>{bucket.credits.unlimited === null ? '尚未报告' : bucket.credits.unlimited ? '是' : '否'}</dd></div>
        <div><dt>credits 余额</dt><dd>{bucket.credits.balance === null ? '尚未报告' : `${bucket.credits.balance}（币种未知）`}</dd></div>
      </>}
    </dl></details>
  </div>;
}
function Attempt({ attempt }: { attempt: NativeQuotaAttempt }) {
  const evidence = attempt.evidence;
  if (!evidence) return <p className="native-quota-note">当前原生会话尚未报告额度窗口。</p>;
  return <>
    <p className="native-quota-note">来源 · {describeQuotaSource(evidence.source).detailLabel}{!attempt.observation_current && ' · 上次报告'}</p>
    {evidence.incomplete && <Notice compact tone="warning">部分额度字段缺失，仅显示已报告内容。</Notice>}
    {evidence.buckets.map(bucket => <Bucket key={bucket.bucket_key} bucket={bucket} source={evidence.source} current={attempt.observation_current}/>)}
    {!evidence.buckets.length && <p className="native-quota-note">额度窗口尚未完整报告。</p>}
  </>;
}

/** Reads already-observed native quota. It never requests account credentials or resumption. */
export default function NativeQuotaWindows({ api, projectId, scope, connected, visible = true, instanceId, sessionId, refreshKey, onFailure }: {
  api: ApiClient; projectId: string; scope: ProcessResourceScope; connected: boolean; visible?: boolean;
  instanceId?: string | null; sessionId?: string | null; refreshKey?: string; onFailure?: (error: ApiFailure) => void;
}) {
  const active = useLabActivity(); const failure = useLatest(onFailure);
  const key = JSON.stringify([projectId, api.conversationId ?? 'default', scope, instanceId ?? null, sessionId ?? null]);
  const [loaded, setLoaded] = useState<{ key: string; api: ApiClient; value: NativeQuotaView } | null>(null);
  const [loading, setLoading] = useState(false); const [error, setError] = useState(''); const [refresh, setRefresh] = useState(0);
  useEffect(() => { setError(''); }, [key]);
  const quotaGeneration = useRef(0);
  const quotaBusy = useRef(false);
  const quotaAbort = useRef<AbortController | null>(null);
  const readQuota = useCallback(async () => {
    if (!active || !connected || !visible || quotaBusy.current || document.visibilityState === 'hidden' || document.hidden) return;
    const expected = quotaGeneration.current;
    const abort = quotaAbort.current;
    if (!abort || abort.signal.aborted) return;
    quotaBusy.current = true; setLoading(true);
    try {
      const value = scope.kind === 'run'
        ? await api.runNativeQuota(projectId, scope.task_id, scope.run_id, abort.signal)
        : await api.coordinatorNativeQuota(projectId, abort.signal);
      if (value.project_id !== projectId || value.conversation_id !== (api.conversationId ?? 'default') || !sameScope(value.scope, scope)
        || value.attempts.some(item => instanceId && item.instance_id !== instanceId || sessionId && item.session_id !== sessionId)) {
        throw new ApiError('native_quota_scope_mismatch', '返回的额度报告不属于所选会话，请刷新会话状态。', 409);
      }
      if (expected === quotaGeneration.current) { setLoaded({ key, api, value }); setError(''); }
    } catch (failed) {
      if (expected === quotaGeneration.current) { const next = asApiError(failed); setError(next.status === 404 ? OUTDATED_SERVICE : next.message); failure.current?.(next); }
    } finally {
      quotaBusy.current = false;
      if (expected === quotaGeneration.current) setLoading(false);
    }
  }, [api, projectId, key, connected, visible, active, refresh, refreshKey, failure]);
  useEffect(() => {
    quotaGeneration.current += 1;
    quotaBusy.current = false;
    quotaAbort.current?.abort();
    if (!active || !connected || !visible) {
      quotaAbort.current = null;
      setLoading(false);
      return;
    }
    const abort = new AbortController();
    quotaAbort.current = abort;
    return () => {
      quotaGeneration.current += 1;
      quotaBusy.current = false;
      abort.abort();
      if (quotaAbort.current === abort) quotaAbort.current = null;
    };
  }, [readQuota, active, connected, visible]);
  usePushDrivenRefresh({
    enabled: active && connected && visible,
    scopeKey: readQuota,
    onRefresh: readQuota,
    topics: ['conversation', 'agents'],
    match: (topic, payload) => {
      if (topic === 'resync' || topic === 'agents') return true;
      if (topic === 'conversation') return (payload as { project_id: string }).project_id === projectId;
      return false;
    },
    debounceMs: 800,
    liveFallbackMs: 45_000,
    fallbackMs: 15_000,
  });
  const value = loaded?.key === key ? loaded.value : null;
  const attempts = value?.attempts.filter((item, index, all) => item.evidence || item.observation_current || index === all.length - 1) ?? [];
  const stale = !!error || !connected || loaded?.api !== api;
  return <section className="native-quota-windows" aria-label="额度窗口">
    <header><h4>额度窗口</h4><IconButton size="sm" label="刷新额度" icon={<RefreshCw size={16}/>} busy={loading} disabled={!active || !connected || loading} onClick={() => setRefresh(count => count + 1)}/></header>
    {error && <ErrorNotice compact tone="error" role="alert" summary={error === OUTDATED_SERVICE ? OUTDATED_SERVICE : '额度读取失败，请重试。'} detail={error}/>}
    {!value && loading && <InlineLoading>正在读取额度…</InlineLoading>}
    {!value && !loading && !error && <p className="native-quota-note">{connected ? '尚未读取额度。' : '连接恢复后读取。'}</p>}
    {value && !attempts.length && <p className="native-quota-note">此会话尚未报告额度窗口。</p>}
    {attempts.map((attempt, index) => <div key={attempt.attempt_id} className="native-quota-attempt">
      {attempts.length > 1 && <h5>{attempt.observation_current && !stale ? '当前进程' : `历史进程 ${index + 1}`}</h5>}
      <Attempt attempt={stale ? { ...attempt, observation_current: false } : attempt}/>
    </div>)}
  </section>;
}

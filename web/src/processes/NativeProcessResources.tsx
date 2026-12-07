import { useEffect, useState } from 'react';
import { RefreshCw } from 'lucide-react';
import { ApiError, asApiError, type ApiClient, type ApiError as ApiFailure } from '../api';
import {
  getServiceStreamStatus,
  subscribeServiceEvent,
  subscribeServiceStreamStatus,
} from '../events/serviceEventStream';
import { IconButton, InlineLoading, Notice } from '../ui';
import { ErrorNotice } from '../settings/ErrorNotice';
import { useLabActivity } from '../labActivity';
import { useLatest } from '../chat/useCommand';
import type { ProcessResourceBindingState, ProcessResourceScope, ProcessResourceView } from './types';

const OUTDATED_SERVICE = '本地服务版本较旧，请打开最新启动链接。';
const NO_READING: Record<ProcessResourceBindingState, string> = {
  observing: '正在读取原生进程资源。', starting: '原生进程启动中。', stopping: '原生进程停止中。',
  needs_reconciliation: '原生进程需要核对。', not_selected: '此对话尚未选择主控。',
  not_started: '主控的原生进程尚未启动。', not_observed: '尚未观察到所选会话的原生进程。',
  not_running: '此原生进程已关闭。', ended: '此运行已结束，没有原生进程。',
  withdrawn: '此运行已撤回，没有原生进程。',
  identity_unavailable: '进程归属未确认，读数未知。',
  unavailable: '此通道暂不支持读取进程资源。',
};

function memory(bytes: number | null) {
  if (bytes === null) return '未取得';
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(2)} GiB`;
  if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(1)} MiB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${bytes} B`;
}
function cpu(percent: number | null) { return percent === null ? '区间未取得' : `${percent.toFixed(1)}%`; }
function sameScope(left: ProcessResourceScope, right: ProcessResourceScope) {
  return left.kind === right.kind && (left.kind !== 'run' || right.kind === 'run' && left.task_id === right.task_id && left.run_id === right.run_id);
}

/** A scoped read of an existing owner; opening this section never starts an Agent. */
export default function NativeProcessResources({ api, projectId, scope, connected, visible = true, instanceId, sessionId, refreshKey, onFailure }: {
  api: ApiClient; projectId: string; scope: ProcessResourceScope; connected: boolean; visible?: boolean;
  instanceId?: string | null; sessionId?: string | null; refreshKey?: string; onFailure?: (error: ApiFailure) => void;
}) {
  const active = useLabActivity(); const failure = useLatest(onFailure);
  const key = JSON.stringify([projectId, api.conversationId ?? 'default', scope, instanceId ?? null, sessionId ?? null]);
  const [loaded, setLoaded] = useState<{ key: string; api: ApiClient; value: ProcessResourceView } | null>(null);
  const [loading, setLoading] = useState(false); const [error, setError] = useState(''); const [refresh, setRefresh] = useState(0);
  useEffect(() => { setError(''); }, [key]);
  useEffect(() => {
    if (!active || !connected || !visible) { setLoading(false); return; }
    let current = true; let busy = false; let settled = false; let liveProcess = false;
    let timer: number | undefined; let pushTimer: number | undefined;
    const abort = new AbortController();
    const clearTimer = () => {
      if (timer !== undefined) { window.clearTimeout(timer); timer = undefined; }
    };
    const clearPushTimer = () => {
      if (pushTimer !== undefined) { window.clearTimeout(pushTimer); pushTimer = undefined; }
    };
    const schedule = () => {
      clearTimer();
      if (!current || settled || document.visibilityState === 'hidden' || document.hidden) return;
      const delay = liveProcess
        ? 5_000
        : getServiceStreamStatus() === 'live'
          ? 30_000
          : 15_000;
      timer = window.setTimeout(() => {
        timer = undefined;
        if (current && !settled && document.visibilityState !== 'hidden' && !document.hidden) void read();
      }, delay);
    };
    const schedulePush = () => {
      if (!current || settled || document.visibilityState === 'hidden' || document.hidden) return;
      clearPushTimer();
      pushTimer = window.setTimeout(() => {
        pushTimer = undefined;
        if (current && !settled && document.visibilityState !== 'hidden' && !document.hidden) void read();
      }, 600);
    };
    async function read() {
      if (!current || busy || document.visibilityState === 'hidden' || document.hidden) return;
      clearTimer(); clearPushTimer();
      busy = true; setLoading(true);
      try {
        const value = scope.kind === 'run'
          ? await api.runProcessResources(projectId, scope.task_id, scope.run_id, abort.signal)
          : await api.coordinatorProcessResources(projectId, abort.signal);
        if (value.project_id !== projectId || value.conversation_id !== (api.conversationId ?? 'default') || !sameScope(value.scope, scope)
          || instanceId && value.instance_id !== instanceId || sessionId && value.session_id !== sessionId) {
          throw new ApiError('process_resource_scope_mismatch', '返回的资源观察不属于所选原生会话，请刷新会话状态。', 409);
        }
        if (current) {
          setLoaded({ key, api, value }); setError('');
          settled = ['ended', 'withdrawn', 'not_selected'].includes(value.state);
          liveProcess = ['observing', 'starting', 'stopping'].includes(value.state);
        }
      } catch (failed) {
        if (current) {
          const next = asApiError(failed); setError(next.status === 404 ? OUTDATED_SERVICE : next.message);
          failure.current?.(next);
        }
      } finally {
        busy = false;
        if (current) { setLoading(false); schedule(); }
      }
    }
    const onWake = () => {
      if (document.visibilityState === 'hidden' || document.hidden) { clearTimer(); clearPushTimer(); return; }
      if (!settled) void read();
    };
    if (document.visibilityState !== 'hidden' && !document.hidden) void read();
    const unsubConv = subscribeServiceEvent('conversation', payload => {
      if (payload.project_id === projectId) schedulePush();
    });
    const unsubAgents = subscribeServiceEvent('agents', () => schedulePush());
    const unsubResync = subscribeServiceEvent('resync', () => schedulePush());
    const unsubStatus = subscribeServiceStreamStatus(() => { if (current && !busy) schedule(); });
    window.addEventListener('focus', onWake); document.addEventListener('visibilitychange', onWake);
    return () => {
      current = false; abort.abort(); clearTimer(); clearPushTimer();
      unsubConv(); unsubAgents(); unsubResync(); unsubStatus();
      window.removeEventListener('focus', onWake); document.removeEventListener('visibilitychange', onWake);
    };
  }, [api, projectId, key, connected, visible, active, refresh, refreshKey, failure]);
  const value = loaded?.key === key ? loaded.value : null;
  const reading = value?.reading;
  const stale = !!error || !connected || loaded?.api !== api;
  const hasRows = !!reading?.processes.length;
  return <section className="native-process-resources" aria-label={scope.kind === 'run' ? '此运行的进程资源' : '当前主控的进程资源'}>
    <header><h4>进程资源</h4><IconButton size="sm" label="刷新进程资源" icon={<RefreshCw size={16}/>} busy={loading} disabled={!active || !connected || loading} onClick={() => setRefresh(count => count + 1)}/></header>
    {error && <ErrorNotice compact tone="error" role="alert" summary={error === OUTDATED_SERVICE ? OUTDATED_SERVICE : '进程资源读取失败，请重试。'} detail={error}/>}
    {!value && loading && <InlineLoading>正在读取进程资源…</InlineLoading>}
    {!value && !loading && !error && <p className="process-resource-note">{connected ? '尚未读取进程资源。' : '连接恢复后读取。'}</p>}
    {value && !value.observation_current && <Notice compact tone="warning">原生会话已变化，等待新读数。</Notice>}
    {value && value.observation_current && !reading && <p className="process-resource-note">{NO_READING[value.state]}</p>}
    {reading && !hasRows && <p className="process-resource-note">{reading.state === 'partial' ? '进程读数不完整，合计未知。' : reading.state === 'identity_unavailable' ? '进程身份未能核对，读数未知。' : reading.state === 'ended' ? '采样时原生进程已关闭。' : reading.state === 'unavailable' ? '暂未取得系统资源读数。' : '系统尚未读到此进程，请稍后刷新。'}</p>}
    {reading && hasRows && <>
      <dl className="process-resource-metrics"><div><dt>CPU{reading.sample_interval_ms !== null && ` · ${(reading.sample_interval_ms / 1000).toFixed(1)} 秒区间`}</dt><dd>{cpu(reading.cpu_percent)}</dd></div><div><dt>RSS 内存</dt><dd>{memory(reading.memory_bytes)}</dd></div></dl>
      {reading.state === 'partial' && <p className="process-resource-warning">读数不完整，合计未知；下方为已确认进程。</p>}
      <p className="process-resource-note">{stale ? '上次观测' : '观测'} · {reading.observed_at_ms === null ? '时间未取得' : new Date(reading.observed_at_ms).toLocaleString()} · {reading.process_count} 个已确认进程</p>
      <details className="process-resource-processes"><summary>进程明细</summary><div className="process-resource-table-wrap"><table><thead><tr><th>PID</th><th>CPU</th><th>RSS</th></tr></thead><tbody>{reading.processes.map(process => <tr key={process.pid}><td>{process.pid}{process.root && <span>原生</span>}</td><td title={process.cpu_interval_ms === null ? '区间未取得' : `${(process.cpu_interval_ms / 1000).toFixed(1)} 秒区间`}>{cpu(process.cpu_percent)}</td><td>{memory(process.memory_bytes)}</td></tr>)}</tbody></table></div>{reading.list_truncated && <p className="process-resource-note">仅显示前 {reading.processes.length} 个进程。</p>}</details>
      <details className="process-resource-basis"><summary>读数含义</summary><p>CPU 100% 为一个逻辑核心；RSS 按进程相加，共享内存会重复计入。</p></details>
    </>}
  </section>;
}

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
import type { ProcessResourceScope } from './types';
import type { NativeBackgroundAttempt, NativeBackgroundTask, NativeBackgroundView } from './backgroundTypes';

const OUTDATED_SERVICE = '本地服务版本较旧，请打开最新启动链接。';
function sameScope(left: ProcessResourceScope, right: ProcessResourceScope) {
  return left.kind === right.kind && (left.kind !== 'run' || right.kind === 'run' && left.task_id === right.task_id && left.run_id === right.run_id);
}
function status(task: NativeBackgroundTask, current: boolean) {
  return task.status === 'running' ? current ? '运行中' : '上次运行中'
    : task.status === 'completed' ? '原生已完成' : task.status === 'failed' ? '原生失败'
      : task.status === 'stopped' ? '原生已停止' : '原生状态未知';
}
function kind(task: NativeBackgroundTask) {
  return task.task_type === 'local_bash' ? '后台 Shell' : task.task_type === 'local_agent' ? '后台 Agent' : task.task_type ?? '原生后台工作';
}
function Attempt({ attempt }: { attempt: NativeBackgroundAttempt }) {
  const evidence = attempt.evidence;
  if (!evidence) return <p className="native-background-note">此原生会话尚未报告后台工作。</p>;
  return <div className="native-background-attempt">
    <p className="native-background-note">{evidence.tasks.length} 项已报告工作{!attempt.observation_current && ' · 上次观测'}</p>
    {evidence.incomplete && <Notice compact tone="warning">部分事件未能关联，清单可能不完整。</Notice>}
    <ul>{evidence.tasks.map(task => <li key={task.native_task_id}>
      <div><strong>{kind(task)}</strong><span data-state={task.status}>{status(task, attempt.observation_current)}</span></div>
      {task.observed_at_ms !== null && <p className="native-background-note">观测 · {new Date(task.observed_at_ms).toLocaleString()}</p>}
      <details><summary>原生标识与时间</summary><dl>
        <div><dt>工作 ID</dt><dd><code>{task.native_task_id}</code></dd></div>
        {task.tool_use_id && <div><dt>工具调用 ID</dt><dd><code>{task.tool_use_id}</code></dd></div>}
        <div><dt>开始观测</dt><dd>{task.started_at_ms === null ? '未报告' : new Date(task.started_at_ms).toLocaleString()}</dd></div>
        {task.ended_at_ms !== null && <div><dt>结束观测</dt><dd>{new Date(task.ended_at_ms).toLocaleString()}</dd></div>}
      </dl></details>
    </li>)}</ul>
  </div>;
}

/** Native lifecycle evidence only, scoped to the selected coordinator or exact Run. */
export default function NativeBackgroundWork({ api, projectId, scope, connected, visible = true, instanceId, sessionId, refreshKey, onFailure }: {
  api: ApiClient; projectId: string; scope: ProcessResourceScope; connected: boolean; visible?: boolean;
  instanceId?: string | null; sessionId?: string | null; refreshKey?: string; onFailure?: (error: ApiFailure) => void;
}) {
  const active = useLabActivity(); const failure = useLatest(onFailure);
  const key = JSON.stringify([projectId, api.conversationId ?? 'default', scope, instanceId ?? null, sessionId ?? null]);
  const [loaded, setLoaded] = useState<{ key: string; api: ApiClient; value: NativeBackgroundView } | null>(null);
  const [loading, setLoading] = useState(false); const [error, setError] = useState(''); const [refresh, setRefresh] = useState(0);
  useEffect(() => { setError(''); }, [key]);
  useEffect(() => {
    if (!active || !connected || !visible) { setLoading(false); return; }
    let current = true; let busy = false; let hasRunningWork = false;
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
      if (!current || document.visibilityState === 'hidden' || document.hidden) return;
      const streamLive = getServiceStreamStatus() === 'live';
      const delay = hasRunningWork
        ? (streamLive ? 10_000 : 5_000)
        : (streamLive ? 30_000 : 15_000);
      timer = window.setTimeout(() => {
        timer = undefined;
        if (current && document.visibilityState !== 'hidden' && !document.hidden) void read();
      }, delay);
    };
    const schedulePush = () => {
      if (!current || document.visibilityState === 'hidden' || document.hidden) return;
      clearPushTimer();
      pushTimer = window.setTimeout(() => {
        pushTimer = undefined;
        if (current && document.visibilityState !== 'hidden' && !document.hidden) void read();
      }, 600);
    };
    async function read() {
      if (!current || busy || document.visibilityState === 'hidden' || document.hidden) return;
      clearTimer(); clearPushTimer();
      busy = true; setLoading(true);
      try {
        const value = scope.kind === 'run'
          ? await api.runNativeBackground(projectId, scope.task_id, scope.run_id, abort.signal)
          : await api.coordinatorNativeBackground(projectId, abort.signal);
        if (value.project_id !== projectId || value.conversation_id !== (api.conversationId ?? 'default') || !sameScope(value.scope, scope)
          || value.attempts.some(item => instanceId && item.instance_id !== instanceId || sessionId && item.session_id !== sessionId)) {
          throw new ApiError('native_background_scope_mismatch', '返回的后台工作不属于所选会话，请刷新会话状态。', 409);
        }
        if (current) {
          setLoaded({ key, api, value }); setError('');
          hasRunningWork = value.attempts.some(item => item.observation_current && item.evidence?.tasks.some(task => task.status === 'running'));
        }
      } catch (failed) {
        if (current) { const next = asApiError(failed); setError(next.status === 404 ? OUTDATED_SERVICE : next.message); failure.current?.(next); }
      } finally {
        busy = false;
        if (current) { setLoading(false); schedule(); }
      }
    }
    const onWake = () => {
      if (document.visibilityState === 'hidden' || document.hidden) { clearTimer(); clearPushTimer(); return; }
      void read();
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
  const attempts = value?.attempts.filter((item, index, all) => item.evidence || item.observation_current || index === all.length - 1) ?? [];
  const stale = !!error || !connected || loaded?.api !== api;
  return <section className="native-background-work" aria-label="后台工作">
    <header><h4>后台工作</h4><IconButton size="sm" label="刷新后台工作" icon={<RefreshCw size={16}/>} busy={loading} disabled={!active || !connected || loading} onClick={() => setRefresh(count => count + 1)}/></header>
    {error && <ErrorNotice compact tone="error" role="alert" summary={error === OUTDATED_SERVICE ? OUTDATED_SERVICE : '后台工作读取失败，请重试。'} detail={error}/>}
    {!value && loading && <InlineLoading>正在读取后台工作…</InlineLoading>}
    {!value && !loading && !error && <p className="native-background-note">{connected ? '尚未读取后台工作。' : '连接恢复后读取。'}</p>}
    {value && !attempts.length && <p className="native-background-note">此会话尚未报告后台工作。</p>}
    {value && attempts.map((attempt, index) => <div key={attempt.attempt_id}>
      {attempts.length > 1 && <h5>{attempt.observation_current && !stale ? '当前进程' : `历史进程 ${index + 1}`}</h5>}
      <Attempt attempt={stale ? { ...attempt, observation_current: false } : attempt}/>
    </div>)}
  </section>;
}

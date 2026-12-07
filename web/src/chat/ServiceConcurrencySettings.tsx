import { useCallback, useEffect, useRef, useState } from 'react';
import { RefreshCw, X } from 'lucide-react';
import { asApiError, newId, type ApiClient, type ApiError } from '../api';
import { usePushDrivenRefresh } from '../events/serviceEventStream';
import { Button, IconButton, Notice, errorDetail } from '../ui';
import CommandNotice from './CommandNotice';
import { useCommand, useLatest } from './useCommand';
import { useContextDraft, useContextDraftWork } from './useContextDraft';
import type { AgentInstance } from './types';
import type { ServiceConcurrencyLimits, ServiceConcurrencySnapshot } from './concurrency';

const SCOPE = 'service-concurrency';
const valid = (value: number) => Number.isInteger(value) && value > 0 && value <= 4294967295;
const equal = (left: ServiceConcurrencyLimits | null, right: ServiceConcurrencyLimits | null) => JSON.stringify(left) === JSON.stringify(right);

/** All Projects share these optional limits; current native processes retain their reservations. */
export default function ServiceConcurrencySettings({ api, projectId, instances = [], active, connected, disabled = false, onFailure, onPendingChange }: {
  api: ApiClient; projectId: string; instances?: AgentInstance[]; active: boolean; connected: boolean; disabled?: boolean;
  onFailure: (error: ApiError) => void; onPendingChange: (pending: boolean) => void;
}) {
  const apiRef = useLatest(api); const failure = useLatest(onFailure); const command = useCommand(onFailure);
  const [snapshot, setSnapshot] = useState<ServiceConcurrencySnapshot | null>(null);
  const [base, setBase] = useContextDraft<{ version: string; limits: ServiceConcurrencyLimits } | null>(SCOPE, 'base', () => null);
  const [limits, setLimits] = useContextDraft<ServiceConcurrencyLimits | null>(SCOPE, 'limits', () => null);
  const [loading, setLoading] = useState(false); const [error, setError] = useState<string | null>(null); const [request, setRequest] = useState(0); const [saved, setSaved] = useState(false);
  const [open, setOpen] = useState(false);
  const dirty = !!limits && !equal(limits, base?.limits ?? null);
  const needsReview = !!base && !!snapshot && base.version !== snapshot.version;
  const locked = disabled || command.locked;
  useContextDraftWork(SCOPE, 'form', '全服务并行设置', dirty, true);
  useEffect(() => { onPendingChange(command.locked); return () => onPendingChange(false); }, [command.locked, onPendingChange]);
  const generationRef = useRef(0);
  const readingRef = useRef(false);
  const abortRef = useRef<AbortController | null>(null);
  const commandLockedRef = useLatest(command.locked);
  const readConcurrency = useCallback(async () => {
    if (!active || !open || !connected || readingRef.current || document.visibilityState === 'hidden') return;
    const expected = generationRef.current;
    const controller = abortRef.current;
    if (!controller || controller.signal.aborted) return;
    readingRef.current = true; setLoading(true);
    try {
      const next = await api.serviceConcurrency(controller.signal);
      if (expected === generationRef.current) { setSnapshot(next); setError(null); }
    } catch (failed) {
      if (expected === generationRef.current) {
        const next = asApiError(failed);
        setError(errorDetail(failed));
        if (next.status === 401 || next.status === 403) failure.current(next);
      }
    } finally {
      readingRef.current = false;
      if (expected === generationRef.current) setLoading(false);
    }
  }, [api, active, open, connected, request, failure]);
  useEffect(() => {
    generationRef.current += 1;
    readingRef.current = false;
    abortRef.current?.abort();
    if (!active || !open || !connected) {
      abortRef.current = null;
      setLoading(false);
      return;
    }
    const controller = new AbortController();
    abortRef.current = controller;
    return () => {
      generationRef.current += 1;
      readingRef.current = false;
      controller.abort();
      if (abortRef.current === controller) abortRef.current = null;
    };
  }, [readConcurrency, active, open, connected]);
  usePushDrivenRefresh({
    enabled: active && open && connected,
    scopeKey: readConcurrency,
    onRefresh: readConcurrency,
    topics: ['service', 'conversation', 'agents'],
    debounceMs: 600,
    liveFallbackMs: 30_000,
    fallbackMs: 8_000,
    refreshOnFocus: false,
    shouldAutoRefresh: () => !commandLockedRef.current,
  });
  useEffect(() => {
    if (!snapshot || command.locked || dirty) return;
    setBase({ version: snapshot.version, limits: snapshot.usage.limits }); setLimits(snapshot.usage.limits);
  }, [snapshot, command.locked, dirty, setBase, setLimits]);
  function change(next: ServiceConcurrencyLimits) { if (!locked) { setLimits(next); setSaved(false); } }
  function reset() { if (!snapshot || locked) return; setBase({ version: snapshot.version, limits: snapshot.usage.limits }); setLimits(snapshot.usage.limits); command.clear(); setSaved(false); }
  const validLimits = !!limits && (limits.max_live_processes === null || valid(limits.max_live_processes)) && limits.instance_limits.every(item => valid(item.max_concurrent)) && Object.values(limits.runtime_limits).every(valid);
  function save() {
    if (!connected || locked || command.conflict || !base || !limits || needsReview || !validLimits || !dirty) return;
    const body = { command_id: newId('command'), expected_version: base.version, limits };
    command.execute(() => apiRef.current.setServiceConcurrency(body), next => { setSnapshot(next); setBase({ version: next.version, limits: next.usage.limits }); setLimits(next.usage.limits); setSaved(true); });
  }
  const runtimeLabels = new Map(instances.map(item => [item.runtime, item.runtime_label ?? item.runtime]));
  const runtimes = [...new Set([...instances.map(item => item.runtime), ...Object.keys(snapshot?.usage.runtimes ?? {}), ...Object.keys(limits?.runtime_limits ?? {})])];
  const addableInstances = instances.filter(instance => !limits?.instance_limits.some(item => item.project_id === projectId && item.instance_id === instance.instance_id));
  return <section className="service-concurrency" aria-label="全服务并行设置" onKeyDown={event => { if (!event.nativeEvent.isComposing && event.key === 'Enter' && event.target instanceof HTMLInputElement) { event.preventDefault(); event.stopPropagation(); save(); } }}>
    <details open={open} onToggle={event => setOpen(event.currentTarget.open)}><summary>全服务并行 <small>{snapshot ? `${snapshot.usage.working_sessions} 个工作会话` : '按需设置'}</small></summary>
      <header><p>{snapshot ? `${snapshot.usage.live_processes} 个原生进程 · ${snapshot.usage.working_sessions} 个工作会话` : loading ? '正在读取全服务占用…' : '尚未取得全服务占用'}</p><IconButton size="xs" label="刷新并行占用" icon={<RefreshCw size={14}/>} disabled={!connected || loading || command.locked} busy={loading} onClick={() => setRequest(value => value + 1)}/></header>
      {error !== null && <Notice compact tone="error" detail={error}>全服务占用没有载入，请重试。</Notice>}
      {limits && <fieldset disabled={locked || !connected}>
        <label className="concurrency-global"><span><input type="checkbox" checked={limits.max_live_processes !== null} onChange={event => change({ ...limits, max_live_processes: event.target.checked ? Math.max(1, snapshot?.usage.live_processes ?? 1) : null })}/>全服务原生进程上限</span>{limits.max_live_processes !== null && <input aria-label="全服务原生进程上限" type="number" min="1" max="4294967295" step="1" required value={limits.max_live_processes} aria-invalid={!valid(limits.max_live_processes) || undefined} onChange={event => change({ ...limits, max_live_processes: Number(event.target.value) })}/>}</label>
        <div className="concurrency-group"><h4>实例并行 <small>同项目跨对话合计</small></h4>{limits.instance_limits.map(item => { const instance = item.project_id === projectId ? instances.find(value => value.instance_id === item.instance_id) : undefined; const used = snapshot?.usage.instances.find(value => value.project_id === item.project_id && value.instance_id === item.instance_id)?.working_sessions; const label = instance?.label ?? item.instance_id; return <div className="concurrency-limit-row" key={`${item.project_id}:${item.instance_id}`}><span title={`${item.project_id} · ${item.instance_id}`}><strong>{label}</strong><small>{item.project_id === projectId ? '当前项目' : `项目 ${item.project_id}`}{used !== undefined && ` · ${used} 个工作会话`}</small></span><input type="number" min="1" max="4294967295" step="1" required aria-label={`${label} 的实例并行上限`} value={item.max_concurrent} aria-invalid={!valid(item.max_concurrent) || undefined} onChange={event => change({ ...limits, instance_limits: limits.instance_limits.map(value => value === item ? { ...value, max_concurrent: Number(event.target.value) } : value) })}/><IconButton size="xs" label={`移除 ${label} 的并行上限`} icon={<X size={14}/>} onClick={() => change({ ...limits, instance_limits: limits.instance_limits.filter(value => value !== item) })}/></div>; })}{addableInstances.length > 0 && <select className="select" aria-label="添加实例并行上限" value="" onChange={event => { if (event.target.value) change({ ...limits, instance_limits: [...limits.instance_limits, { project_id: projectId, instance_id: event.target.value, max_concurrent: 1 }] }); }}><option value="">为一个实例设置上限…</option>{addableInstances.map(instance => <option key={instance.instance_id} value={instance.instance_id}>{instance.label}</option>)}</select>}</div>
        <div className="concurrency-group"><h4>Agent 并行 <small>全服务合计</small></h4>{Object.entries(limits.runtime_limits).map(([runtime, limit]) => <div className="concurrency-limit-row" key={runtime}><span><strong>{runtimeLabels.get(runtime) ?? runtime}</strong>{snapshot && <small>{snapshot.usage.runtimes[runtime] ?? 0} 个工作会话</small>}</span><input type="number" min="1" max="4294967295" step="1" required aria-label={`${runtimeLabels.get(runtime) ?? runtime} 的全服务并行上限`} value={limit} aria-invalid={!valid(limit) || undefined} onChange={event => change({ ...limits, runtime_limits: { ...limits.runtime_limits, [runtime]: Number(event.target.value) } })}/><IconButton size="xs" label={`移除 ${runtimeLabels.get(runtime) ?? runtime} 的并行上限`} icon={<X size={14}/>} onClick={() => { const next = { ...limits.runtime_limits }; delete next[runtime]; change({ ...limits, runtime_limits: next }); }}/></div>)}{runtimes.some(runtime => !(runtime in limits.runtime_limits)) && <select className="select" aria-label="添加 Agent 并行上限" value="" onChange={event => { if (event.target.value) change({ ...limits, runtime_limits: { ...limits.runtime_limits, [event.target.value]: 1 } }); }}><option value="">为一个 Agent 设置上限…</option>{runtimes.filter(runtime => !(runtime in limits.runtime_limits)).map(runtime => <option key={runtime} value={runtime}>{runtimeLabels.get(runtime) ?? runtime}</option>)}</select>}</div>
      </fieldset>}
      <CommandNotice command={command} connected={connected} onReview={async () => { setSnapshot(await apiRef.current.serviceConcurrency()); }}/>
      {needsReview && <Notice compact tone="warning">全服务设置已被更新。<Button size="sm" variant="quiet" disabled={locked || !snapshot} onClick={() => { if (snapshot) { setBase({ version: snapshot.version, limits: snapshot.usage.limits }); command.clear(); } }}>保留填写</Button></Notice>}
      <footer>{dirty && <Button size="sm" variant="quiet" disabled={locked || !snapshot} onClick={reset}>还原</Button>}<Button size="sm" disabled={!connected || locked || command.conflict || needsReview || !dirty || !validLimits} busy={command.busy} onClick={save}>保存并行设置</Button>{saved && <span role="status">已保存</span>}</footer>
    </details>
  </section>;
}

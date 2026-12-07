import { useCallback, useEffect, useRef, useState } from 'react';
import { ArrowDownLeft, ArrowUpRight, FilePlus2 } from 'lucide-react';
import { ApiClient, asApiError, type ApiError } from '../api';
import { usePushDrivenRefresh } from '../events/serviceEventStream';
import { Button, InlineLoading, Notice, StatusChip, Tag } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { useLatest } from '../chat/useCommand';
import MaterialRow from './MaterialRow';
import { inputState, materialKey, materialRef } from './presentation';
import type { MaterialInputGroup, MaterialOrigin, MaterialRef, RunMaterials as RunMaterialPage, RunMaterialsQuery } from './types';

type ReadMode = 'refresh' | 'inputs' | 'outputs';

/** Each exact Run owns its independently paged input groups and output versions. */
export default function RunMaterialsSection({ api, projectId, taskId, runId, connected, onOpen, onRegister, onFailure }: {
  api: ApiClient; projectId: string; taskId: string; runId: string; connected: boolean;
  onOpen: (value: MaterialRef) => void; onRegister: (origin: MaterialOrigin) => void; onFailure: (error: ApiError) => void;
}) {
  const [data, setData] = useState<RunMaterialPage | null>(null); const dataRef = useLatest(data);
  const [loading, setLoading] = useState<ReadMode | null>(null); const [errors, setErrors] = useState<Partial<Record<ReadMode, string>>>({});
  const generation = useRef(0); const inFlight = useRef(false); const failure = useLatest(onFailure);
  const read = useCallback(async (mode: ReadMode = 'refresh') => {
    if (!connected || inFlight.current) return;
    const current = dataRef.current;
    if (mode === 'inputs' && (current?.input_groups_next_before === null || current?.input_groups_next_before === undefined)) return;
    if (mode === 'outputs' && (current?.outputs_next_after === null || current?.outputs_next_after === undefined)) return;
    const query: RunMaterialsQuery = mode === 'inputs' ? { input_before: current!.input_groups_next_before! } : mode === 'outputs' ? { outputs_after: current!.outputs_next_after! } : {};
    const expected = generation.current; inFlight.current = true; setLoading(mode);
    try {
      const next = mode === 'refresh' ? await api.runMaterials(projectId, taskId, runId) : await api.runMaterials(projectId, taskId, runId, query);
      if (generation.current !== expected) return;
      setData(previous => mergeRunPage(previous, next, mode)); setErrors(previous => ({ ...previous, [mode]: undefined }));
    } catch (failed) {
      if (generation.current === expected) { const next = asApiError(failed); setErrors(previous => ({ ...previous, [mode]: next.message })); failure.current(next); }
    } finally { if (generation.current === expected) { inFlight.current = false; setLoading(null); } }
  }, [api, projectId, taskId, runId, connected, dataRef, failure]);
  useEffect(() => {
    generation.current++; inFlight.current = false;
    if (!connected) { setLoading(null); }
    return () => { generation.current++; inFlight.current = false; };
  }, [read, connected]);
  usePushDrivenRefresh({
    enabled: connected,
    scopeKey: read,
    onRefresh: () => read(),
    topics: ['conversation'],
    match: (topic, payload) => topic === 'resync' || (topic === 'conversation' && (payload as { project_id: string }).project_id === projectId),
    debounceMs: 500,
    liveFallbackMs: 45_000,
    fallbackMs: 8_000,
    refreshOnFocus: false,
  });

  return <section aria-label="本运行材料">
    {errors.refresh && <ErrorNotice tone="error" role="alert" summary="本运行材料读取失败，请重试。" detail={errors.refresh}><Button size="sm" disabled={!connected || !!loading} onClick={() => void read()}>重新读取</Button></ErrorNotice>}
    {!data ? loading ? <InlineLoading>正在读取本运行材料…</InlineLoading> : !connected ? <Notice tone="warning">连接恢复后可读取本运行的材料。</Notice> : null : <>
      <section className="task-run-inputs"><header className="task-run-materials-header"><h4><ArrowDownLeft size={16}/>本运行冻结输入</h4><span className="materials-count">已载入 {data.input_groups.length} / {data.input_groups_total} 组</span></header>
        {data.input_groups.length ? data.input_groups.map(group => <InputGroup key={group.revision} group={group} onOpen={onOpen}/>) : <p>本运行尚无已冻结的输入组。</p>}
        {errors.inputs && <ErrorNotice tone="error" role="alert" summary="更早输入组加载失败，请重试。" detail={errors.inputs}/>}
        {data.input_groups_next_before !== null && <Button size="sm" className="full-width" disabled={!connected || !!loading} busy={loading === 'inputs'} onClick={() => void read('inputs')}>加载更早输入组</Button>}
      </section>
      <section className="task-run-outputs"><header><h4><ArrowUpRight size={16}/>本运行成果</h4><Button size="sm" icon={<FilePlus2 size={14}/>} disabled={!connected} onClick={() => onRegister({ task_id: taskId, run_id: runId, revision: data.adopted_revision })}>登记本轮成果</Button></header>
        <p className="materials-count">已载入 {data.outputs.length} / {data.outputs_total} 个成果版本</p>
        {data.outputs.length ? <ul>{data.outputs.map(output => <li key={materialKey(output)}><MaterialRow value={output} onClick={() => onOpen(materialRef(output))}/></li>)}</ul> : <p>尚未登记本运行成果。</p>}
        {errors.outputs && <ErrorNotice tone="error" role="alert" summary="更多成果加载失败，请重试。" detail={errors.outputs}/>}
        {data.outputs_next_after !== null && <Button size="sm" className="full-width" disabled={!connected || !!loading} busy={loading === 'outputs'} onClick={() => void read('outputs')}>加载更多本轮成果</Button>}
      </section>
    </>}
  </section>;
}

function InputGroup({ group, onOpen }: { group: MaterialInputGroup; onOpen: (value: MaterialRef) => void }) {
  return <section className="task-input-group" aria-label={`要求 r${group.revision} 的冻结输入`}>
    <header><h5>要求 r{group.revision} 的输入</h5><span><StatusChip tone={group.delivered_turn_id ? 'blue' : 'neutral'}>{group.delivered_turn_id ? '输入组已送达' : '输入组待送达'}</StatusChip><StatusChip tone={group.revision_adopted ? 'green' : 'neutral'}>{group.revision_adopted ? '已采用此要求' : '要求采用待确认'}</StatusChip></span></header>
    {group.inputs.length ? <ul>{group.inputs.map(input => { const state = inputState(input); return <li key={materialKey(input)}><button type="button" onClick={() => onOpen(materialRef(input))}><span>{input.title}</span><Tag>v{input.version}</Tag></button><StatusChip tone={state.tone === 'success' ? 'green' : state.tone === 'info' ? 'blue' : 'neutral'}>{state.label}</StatusChip></li>; })}</ul> : <p>这个要求修订没有绑定输入资料。</p>}
  </section>;
}

function mergeRunPage(current: RunMaterialPage | null, next: RunMaterialPage, mode: ReadMode): RunMaterialPage {
  if (!current) return next;
  const groups = new Map(current.input_groups.map(group => [group.revision, group]));
  for (const group of next.input_groups) groups.set(group.revision, group);
  const input_groups = [...groups.values()].sort((a, b) => b.revision - a.revision);
  const incoming = new Set(next.outputs.map(materialKey));
  const outputs = mode === 'outputs' ? [...current.outputs.filter(item => !incoming.has(materialKey(item))), ...next.outputs] : [...next.outputs, ...current.outputs.filter(item => !incoming.has(materialKey(item)))];
  return { ...next, input_groups, outputs,
    input_groups_next_before: mode === 'inputs' ? next.input_groups_next_before : current.input_groups_next_before ?? (next.input_groups_total > input_groups.length ? next.input_groups_next_before : null),
    outputs_next_after: mode === 'outputs' ? next.outputs_next_after : current.outputs_next_after ?? (next.outputs_total > outputs.length ? next.outputs_next_after : null),
  };
}

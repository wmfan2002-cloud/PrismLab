import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { ArrowUpRight, FolderInput } from 'lucide-react';
import { ApiClient, asApiError, newId, type ApiError, type TaskDetail } from '../api';
import { usePushDrivenRefresh } from '../events/serviceEventStream';
import { Button, Field, InlineLoading, Modal, ModalFooter, Notice, Tag } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import CommandNotice from '../chat/CommandNotice';
import { useCommand, useLatest } from '../chat/useCommand';
import { useLabActivity, useLabWork } from '../labActivity';
import { runName } from '../chat/taskPresentation';
import TechnicalDetails from '../chat/TechnicalDetails';
import { useTaskMetadata } from '../chat/useTaskMetadata';
import type { AgentInstance } from '../chat/types';
import MaterialSelection, { type MaterialOption } from './MaterialSelection';
import MaterialWorkspace from './MaterialWorkspace';
import MaterialVersionPreview from './MaterialVersionPreview';
import RunMaterialsSection from './RunMaterials';
import { materialKey, materialRef } from './presentation';
import type { MaterialOrigin, MaterialPage, MaterialRef, TaskMaterials as TaskMaterialsView } from './types';

/** The Run's frozen input/output view stays separate from the next dispatch's editable input selection. */
export default function TaskMaterialsSection({ api, projectId, taskId, runId, connected: serviceConnected, onFailure, instances = [], onOpenRun, onRunChange, task, embedded = false, visible = true, onPendingChange }: {
  api: ApiClient; projectId: string; taskId: string; runId: string | null; connected: boolean; onFailure: (error: ApiError) => void;
  task?: TaskDetail; instances?: AgentInstance[]; onOpenRun?: (taskId: string, runId: string) => void; onRunChange?: (runId: string | null) => void;
  embedded?: boolean; visible?: boolean; onPendingChange?: (pending: boolean) => void;
}) {
  const active = useLabActivity(); const connected = serviceConnected && active; const key = `${projectId}:${taskId}`;
  const [loaded, setLoaded] = useState<{ key: string; value: TaskMaterialsView } | null>(null); const [loading, setLoading] = useState(false); const [error, setError] = useState('');
  const [loadingMore, setLoadingMore] = useState(false); const [moreError, setMoreError] = useState(''); const loadedRef = useLatest(loaded);
  const [editing, setEditing] = useState<TaskMaterialsView | null>(null); const [saved, setSaved] = useState('');
  const [workspace, setWorkspace] = useState<{ initial?: MaterialRef; origin?: MaterialOrigin; create?: 'workspace_file' } | null>(null);
  const [preview, setPreview] = useState<MaterialRef | null>(null);
  const section = useRef<HTMLElement>(null); const opener = useRef<HTMLElement | null>(null); const readingViewport = useRef<HTMLElement | null>(null); const scroll = useRef(0); const returning = useRef(false);
  const pending = !!editing || !!workspace; const pendingChange = useLatest(onPendingChange);
  useEffect(() => { pendingChange.current?.(pending); return () => pendingChange.current?.(false); }, [pending, pendingChange]);
  useEffect(() => { setPreview(null); returning.current = false; }, [key, runId]);
  useLayoutEffect(() => {
    if (!visible || preview || !returning.current) return;
    returning.current = false; if (readingViewport.current) readingViewport.current.scrollTop = scroll.current;
    if (opener.current?.isConnected) opener.current.focus({ preventScroll: true });
  }, [preview, visible]);
  const generation = useRef(0); const inFlight = useRef(false); const failure = useLatest(onFailure);
  const value = loaded?.key === key ? loaded.value : null;
  const metadata = useTaskMetadata(api, projectId, onRunChange ? taskId : null, connected, task, value?.task_version);
  const read = useCallback(async (more = false) => {
    const current = loadedRef.current?.key === key ? loadedRef.current.value : null;
    if (!connected || !visible || inFlight.current || (more && (current?.runs_next_after === null || current?.runs_next_after === undefined))) return;
    const expected = generation.current; inFlight.current = true; if (more) setLoadingMore(true); else setLoading(true);
    try {
      const next = more ? await api.taskMaterials(projectId, taskId, current!.runs_next_after!) : await api.taskMaterials(projectId, taskId);
      if (generation.current === expected) { setLoaded(previous => ({ key, value: mergeTaskPage(previous?.key === key ? previous.value : null, next, more) })); if (more) setMoreError(''); else setError(''); }
    } catch (failed) { if (generation.current === expected) { const next = asApiError(failed); if (more) setMoreError(next.message); else setError(next.message); failure.current(next); } }
    finally { if (generation.current === expected) { inFlight.current = false; setLoading(false); setLoadingMore(false); } }
  }, [api, projectId, taskId, key, connected, visible, failure, loadedRef]);
  useEffect(() => {
    generation.current++; inFlight.current = false;
    if (!connected || !visible) { setLoading(false); setLoadingMore(false); }
    return () => { generation.current++; inFlight.current = false; };
  }, [read, connected, visible]);
  usePushDrivenRefresh({
    enabled: connected && visible,
    scopeKey: read,
    onRefresh: () => read(),
    topics: ['conversation', 'projects'],
    match: (topic, payload) => {
      if (topic === 'resync') return true;
      if (topic === 'conversation') return (payload as { project_id: string }).project_id === projectId;
      if (topic === 'projects') {
        const target = (payload as { project_id?: string }).project_id;
        return !target || target === projectId;
      }
      return false;
    },
    debounceMs: 500,
    liveFallbackMs: 45_000,
    fallbackMs: editing ? 1_500 : 8_000,
    refreshOnFocus: false,
  });
  function open(ref: MaterialRef) {
    if (!embedded) { setWorkspace({ initial: ref }); return; }
    opener.current = document.activeElement as HTMLElement | null;
    readingViewport.current = section.current?.closest<HTMLElement>('.detail-body, .worker-detail-body, .modal-body') ?? null;
    scroll.current = readingViewport.current?.scrollTop ?? 0; setPreview(ref);
  }
  return <section ref={section} className="task-materials" aria-label="任务资料与成果"><div className="task-materials-content" hidden={!!preview} inert={!!preview}>
    <header className="task-materials-heading"><h3>资料与版本化成果</h3>{value?.editable && <Button size="sm" icon={<FolderInput size={14}/>} disabled={!connected} onClick={() => setEditing(value)}>选择任务输入</Button>}</header>
    {saved && <p className="materials-saved" role="status">{saved}</p>}
    {error && <ErrorNotice tone="error" role="alert" summary="任务材料读取失败，请重试。" detail={error}><Button size="sm" onClick={() => void read()} disabled={!connected || loading}>重新读取材料</Button></ErrorNotice>}
    {!value ? loading ? <InlineLoading>正在读取任务材料…</InlineLoading> : !connected ? <Notice tone="warning">恢复连接后可查看这次运行的材料。</Notice> : null : <>
      {value.editable || !runId ? <section className="task-input-selection"><h4>当前要求的输入 · 要求 r{value.revision}</h4>{value.inputs.length ? <ul className="material-reference-list">{value.inputs.map(input => <li key={materialKey(input)}><button type="button" onClick={() => open(materialRef(input))}><span>{input.title}</span><Tag>v{input.version}</Tag><ArrowUpRight size={14}/></button></li>)}</ul> : <p>尚未选择资料；原有无材料任务仍可照常派发。</p>}</section> : null}
      {!value.editable && value.edit_blocker && <p className="task-materials-blocker">{value.edit_blocker}</p>}
      {onRunChange && value.runs_total > 0 && <div className="task-material-run-choice"><Field label="查看材料所属运行"><select value={runId ?? ''} onChange={event => onRunChange(event.target.value || null)}><option value="">任务当前输入选择</option>{runId && !value.runs.some(run => run.run_id === runId) && <option value={runId}>{runName(metadata.task?.runs ?? [], runId, instances)}</option>}{value.runs.map(run => <option key={run.run_id} value={run.run_id}>{runName(metadata.task?.runs ?? [], run.run_id, instances, run.revision)}</option>)}</select></Field>{metadata.error && <p className="choice-help">运行名称暂未载入。<Button size="sm" variant="quiet" onClick={metadata.retry} disabled={!connected}>重试读取名称</Button></p>}<span className="materials-count">已载入 {value.runs.length} / {value.runs_total} 个运行</span>{moreError && <ErrorNotice tone="error" role="alert" summary="更早运行加载失败，请重试。" detail={moreError}/>}{value.runs_next_after !== null && <Button size="sm" disabled={!connected || loading || loadingMore} busy={loadingMore} onClick={() => void read(true)}>加载更早运行</Button>}</div>}
    </>}
    {runId && <TechnicalDetails values={{ '任务 ID': taskId, '运行 ID': runId }}/>}
    {runId && <RunMaterialsSection key={`${key}:${runId}`} api={api} projectId={projectId} taskId={taskId} runId={runId} connected={connected && visible} onOpen={open} onRegister={origin => setWorkspace({ create: 'workspace_file', origin })} onFailure={onFailure}/>}
    </div>
    {preview && <div className="task-material-preview"><MaterialVersionPreview api={api} projectId={projectId} target={preview} connected={connected && visible} onFailure={onFailure} backLabel="返回资料与成果" onBack={() => { returning.current = true; setPreview(null); }}/><Button size="sm" variant="quiet" onClick={() => setWorkspace({ initial: preview })}>管理此资料</Button></div>}
    {editing && <TaskInputsDialog api={api} projectId={projectId} initial={editing} live={value} connected={connected} onClose={() => setEditing(null)} onSaved={next => { setLoaded(previous => ({ key, value: mergeTaskPage(previous?.key === key ? previous.value : null, next, false) })); setEditing(null); setSaved(`要求 r${next.revision} 的任务输入已保存`); }} onFailure={onFailure}/>}
    {workspace && <MaterialWorkspace api={api} projectId={projectId} connected={connected} initial={workspace.initial} initialCreate={workspace.create} defaultOrigin={workspace.origin} instances={instances} onClose={() => { setWorkspace(null); void read(); }} onOpenRun={onOpenRun} onFailure={onFailure}/>}
  </section>;
}

function TaskInputsDialog({ api, projectId, initial, live, connected, onClose, onSaved, onFailure }: {
  api: ApiClient; projectId: string; initial: TaskMaterialsView; live: TaskMaterialsView | null; connected: boolean; onClose: () => void; onSaved: (value: TaskMaterialsView) => void; onFailure: (error: ApiError) => void;
}) {
  const [base, setBase] = useState(initial); const [inputs, setInputs] = useState<MaterialRef[]>(initial.inputs.map(materialRef));
  const [latest, setLatest] = useState<TaskMaterialsView | null>(null); const [library, setLibrary] = useState<Omit<MaterialPage, 'items'> & { items: MaterialOption[] }>({ items: initial.inputs, total: initial.inputs.length, next_after: null });
  const [loading, setLoading] = useState(false); const [error, setError] = useState(''); const [discard, setDiscard] = useState(false);
  const [reload, setReload] = useState(0); const [pageError, setPageError] = useState(false);
  const command = useCommand(onFailure); const apiRef = useLatest(api); const failure = useLatest(onFailure); const conflictHeading = useRef<HTMLHeadingElement>(null);
  const dirty = JSON.stringify(inputs) !== JSON.stringify(initial.inputs.map(materialRef)); useLabWork('任务输入选择', 'draft', dirty);
  const editable = base.editable && live?.editable !== false;
  const blocker = live?.editable === false ? live.edit_blocker : base.edit_blocker;
  const mounted = useRef(true); useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  useEffect(() => { if (latest) conflictHeading.current?.focus(); }, [latest]);
  useEffect(() => {
    if (!connected) return;
    let active = true; setLoading(true);
    api.materials(projectId).then(page => { if (active) { setLibrary({ ...page, items: [...page.items, ...initial.inputs.filter(input => !page.items.some(item => item.material_id === input.material_id))] }); setError(''); } })
      .catch(failed => { if (active) { const next = asApiError(failed); setError(next.message); setPageError(false); failure.current(next); } }).finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [api, projectId, connected, initial.inputs, failure, reload]);
  async function more() {
    if (!connected || loading || !library.next_after) return;
    setLoading(true);
    try { const next = await api.materials(projectId, library.next_after); if (mounted.current) { setLibrary(current => ({ ...next, items: [...current.items, ...next.items.filter(item => !current.items.some(old => old.material_id === item.material_id))] })); setError(''); } }
    catch (failed) { if (mounted.current) { const next = asApiError(failed); setError(next.message); setPageError(true); failure.current(next); } }
    finally { if (mounted.current) setLoading(false); }
  }
  function close() { if (command.locked) return; if (dirty) setDiscard(true); else onClose(); }
  function save() {
    if (!connected || command.locked || command.conflict || latest || !editable) return;
    const body = { command_id: newId('material-inputs'), expected_task_version: base.task_version, expected_version: base.version, inputs };
    command.execute(() => apiRef.current.setTaskMaterials(projectId, base.task_id, body), onSaved);
  }
  return <><Modal title="选择任务输入" wide onClose={close} closeDisabled={command.locked}><form className="editor-form" onSubmit={event => { event.preventDefault(); save(); }}><div className="modal-body"><p className="form-intro">为要求 r{base.revision} 选择资料版本。执行时固定版本，后续更新不会替换本次输入。</p>{loading && !library.items.length && <InlineLoading>正在读取可用资料…</InlineLoading>}{error && <ErrorNotice tone="error" role="alert" summary="可用资料读取失败，请重试。" detail={error}><Button size="sm" disabled={!connected || loading} onClick={() => pageError ? void more() : setReload(value => value + 1)}>重试读取资料</Button></ErrorNotice>}<MaterialSelection api={api} projectId={projectId} items={library.items} selected={inputs} onChange={setInputs} connected={connected} disabled={command.locked || !editable} onFailure={onFailure} hasMore={!!library.next_after} onLoadMore={() => void more()} loadingMore={loading}/>
      {!editable && <Notice tone="warning">{blocker ?? '任务当前不能修改输入资料。'}</Notice>}
      <CommandNotice command={command} connected={connected} onReview={async () => setLatest(await apiRef.current.taskMaterials(projectId, base.task_id))}/>
      {latest && <section className="material-conflict"><h3 ref={conflictHeading} tabIndex={-1}>最新任务输入 · 要求 r{latest.revision}</h3>{latest.inputs.length ? <ul>{latest.inputs.map(input => <li key={materialKey(input)}>{input.title} · v{input.version}</li>)}</ul> : <p>当前没有选择资料。</p>}{latest.edit_blocker && <p>{latest.edit_blocker}</p>}<Button onClick={() => { setBase(latest); setLatest(null); command.clear(); }}>保留当前选择</Button></section>}
      {!connected && <Notice tone="warning">连接中断，当前选择已保留。</Notice>}
    </div><ModalFooter context={`${inputs.length} 份输入`}><Button onClick={close} disabled={command.locked}>取消</Button><Button type="submit" variant="primary" busy={command.busy} disabled={!connected || command.locked || command.conflict || !!latest || !editable}>保存任务输入</Button></ModalFooter></form></Modal>{discard && <Modal title="放弃未保存的输入选择？" onClose={() => setDiscard(false)}><div className="modal-body"><p>离开后将丢弃本次未保存的选择。</p></div><ModalFooter><Button onClick={() => setDiscard(false)}>继续选择</Button><Button variant="danger" onClick={onClose}>放弃选择</Button></ModalFooter></Modal>}</>;
}

function mergeTaskPage(current: TaskMaterialsView | null, next: TaskMaterialsView, more: boolean): TaskMaterialsView {
  if (!current) return next;
  const incoming = new Set(next.runs.map(run => run.run_id));
  const runs = more ? [...current.runs.filter(run => !incoming.has(run.run_id)), ...next.runs] : [...next.runs, ...current.runs.filter(run => !incoming.has(run.run_id))];
  const stale = BigInt(current.task_version) > BigInt(next.task_version) || (current.task_version === next.task_version && current.revision === next.revision && BigInt(current.version) > BigInt(next.version));
  return { ...(stale ? current : next), runs, runs_total: Math.max(current.runs_total, next.runs_total), runs_next_after: more ? next.runs_next_after : current.runs_next_after ?? (next.runs_total > runs.length ? next.runs_next_after : null) };
}

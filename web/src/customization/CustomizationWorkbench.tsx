import { useCallback, useEffect, useRef, useState } from 'react';
import { ArrowRight, BookOpen, ClipboardList, Copy, PencilLine, Plus, RefreshCw, Search, X } from 'lucide-react';
import { ApiClient, asApiError, type ApiError } from '../api';
import { EmptyState, IconButton, ToastHost, publishToast } from '../ui';
import { ErrorNotice } from '../settings/ErrorNotice';
import { useLabActivity } from '../labActivity';
import { useLatest } from '../chat/useCommand';
import type { AgentInstance, ProjectSnapshot } from '../chat/types';
import TemplateEditor, { CopyTemplateDialog, type ConnectionHelpProps } from './TemplateEditor';
import PlanEditor from './PlanEditor';
import PlanOverview from './PlanOverview';
import type { PlanView, TemplateView } from './types';
import PageActions from '../shell/PageActions';

function mergeVersions<T extends { version: string }>(current: T[], incoming: T[], key: (item: T) => string): T[] {
  const items = new Map(current.map(item => [key(item), item]));
  for (const item of incoming) { const old = items.get(key(item)); if (!old || BigInt(item.version) >= BigInt(old.version)) items.set(key(item), item); }
  return [...items.values()];
}

type WorkbenchProps = ConnectionHelpProps & { api: ApiClient; projectId: string; onOpenTask: (id: string) => void; onTasksChanged: () => Promise<void>; onFailure: (error: ApiError) => void };
export default function CustomizationWorkbench(props: WorkbenchProps) { return <Workbench key={JSON.stringify([props.projectId, props.api.conversationId ?? 'default'])} {...props}/>; }

function Workbench({ api, projectId, onOpenTask, onTasksChanged, onFailure, ...connection }: WorkbenchProps) {
  const active = useLabActivity(); const activeRef = useLatest(active); const apiRef = useLatest(api); const failure = useLatest(onFailure);
  const [templates, setTemplates] = useState<TemplateView[]>([]); const [plans, setPlans] = useState<PlanView[]>([]); const [project, setProject] = useState<ProjectSnapshot | null>(null); const [instances, setInstances] = useState<AgentInstance[]>([]);
  const [reading, setReading] = useState(true); const [error, setError] = useState(''); const [errorDetail, setErrorDetail] = useState('');
  const generation = useRef(0); const [search, setSearch] = useState(''); const [planFilter, setPlanFilter] = useState<'all' | 'draft' | 'materialized'>('all');
  const [templateEditor, setTemplateEditor] = useState<{ initial?: TemplateView } | null>(null); const [copy, setCopy] = useState<TemplateView | null>(null);
  const [planEditor, setPlanEditor] = useState<{ source?: TemplateView; initial?: PlanView } | null>(null); const [overview, setOverview] = useState<PlanView | null>(null);
  const planList = useRef<HTMLDivElement>(null); const savedPlanFocus = useRef<string | null>(null);
  const load = useCallback(async () => {
    const request = ++generation.current; setReading(true); setError('');
    try {
      const [library, projectPlans, snapshot, directory] = await Promise.all([api.templates(), api.plans(projectId), api.project(projectId), api.instances(projectId)]);
      if (request !== generation.current || apiRef.current !== api || !activeRef.current) return;
      setTemplates(current => mergeVersions(current, library.items, item => item.template_id)); setPlans(current => mergeVersions(current, projectPlans.items, item => item.plan_id)); setProject(snapshot); setInstances(directory.items);
    } catch (error) { if (request === generation.current && apiRef.current === api && activeRef.current) { const next = asApiError(error); setError('读取失败，请刷新重试。'); setErrorDetail(next.message); failure.current(next); } }
    finally { if (request === generation.current && apiRef.current === api) setReading(false); }
  }, [api, projectId, apiRef, activeRef, failure]);
  useEffect(() => { if (active) void load(); return () => { generation.current++; }; }, [load, active]);
  useEffect(() => {
    if (!active || planEditor || overview || !savedPlanFocus.current) return;
    [...planList.current?.querySelectorAll<HTMLButtonElement>('button[data-plan-id]') ?? []].find(button => button.dataset.planId === savedPlanFocus.current)?.focus();
    savedPlanFocus.current = null;
  }, [active, planEditor, overview, plans]);
  const query = search.trim().toLocaleLowerCase();
  const matches = (item: TemplateView | PlanView) => `${item.definition.name}\n${item.definition.description}\n${item.definition.steps.map(step => step.title).join('\n')}`.toLocaleLowerCase().includes(query);
  function savedTemplate(template: TemplateView) { setTemplates(items => mergeVersions(items, [template], item => item.template_id)); if (!matches(template)) setSearch(''); setTemplateEditor(null); publishToast({ id: 'customization-saved', message: `模板“${template.definition.name}” v${template.version} 已保存`, tone: 'success', durationMs: 5000 }); }
  function savedPlan(plan: PlanView) {
    setPlans(items => mergeVersions(items, [plan], item => item.plan_id)); savedPlanFocus.current = plan.plan_id;
    if (!matches(plan)) setSearch(''); if (planFilter !== 'all' && planFilter !== plan.state) setPlanFilter(plan.state);
    setPlanEditor(null); publishToast({ id: 'customization-saved', message: plan.state === 'materialized' ? `已创建 ${plan.tasks.length} 项任务，尚未派发` : '计划草稿已保存', tone: 'success', durationMs: 5000 });
    if (plan.state === 'materialized') { setOverview(plan); void onTasksChanged().catch(error => { const next = asApiError(error); setError('任务已创建，列表刷新失败，请刷新重试。'); setErrorDetail(next.message); failure.current(next); }); }
  }
  const visiblePlans = plans.filter(item => matches(item) && (planFilter === 'all' || item.state === planFilter)); const visibleTemplates = templates.filter(matches);
  return <section className="page-content customization-page" aria-label="模板与计划"><h1 className="sr-only">模板与计划</h1><PageActions><IconButton size="sm" label="刷新模板与计划" icon={<RefreshCw size={16}/>} busy={reading} disabled={reading || !active} onClick={() => { void connection.onRefresh(); void load(); }}/><button className="button secondary small" disabled={!connection.connected} onClick={() => setTemplateEditor({})}>创建模板</button><button className="button primary small" disabled={!connection.connected || !project} onClick={() => setPlanEditor({})}><Plus size={16}/>创建计划</button></PageActions>
    {error && <ErrorNotice tone="error" role="alert" summary={error} detail={errorDetail}/>}
    <label className="search-box customization-search"><Search size={16} aria-hidden/><input aria-label="搜索计划与模板" placeholder="搜索名称、用途或步骤" value={search} onChange={event => setSearch(event.target.value)}/>{search && <IconButton label="清空计划搜索" icon={<X size={14}/>} onClick={() => setSearch('')}/>}</label>
    <section className="customization-section"><div className="customization-section-heading"><h2>{project?.conversation_id ? '本对话计划' : '本项目计划'} <span>{project ? plans.length : '待读取'}</span></h2><div className="segmented" role="group" aria-label="计划状态筛选">{([{ id: 'all', label: '全部' }, { id: 'draft', label: '草稿' }, { id: 'materialized', label: '已生成任务' }] as const).map(item => <button type="button" key={item.id} aria-pressed={planFilter === item.id} onClick={() => setPlanFilter(item.id)}>{item.label}</button>)}</div></div>{reading && !project ? <p className="inline-loading">正在读取计划…</p> : !project ? <p className="customization-empty">计划尚未读到，请恢复连接后刷新。</p> : !plans.length ? <EmptyState compact icon={<ClipboardList size={24}/>} title="还没有计划">从空白计划开始，或选择下方模板。</EmptyState> : !visiblePlans.length ? <p className="customization-empty">没有匹配的计划。</p> : <div ref={planList} className="plan-list">{visiblePlans.map(plan => <article key={plan.plan_id}><div><h3>{plan.definition.name}</h3><p>{plan.definition.steps.length} 项工作 · {plan.template_ref ? `模板 v${plan.template_ref.version}` : '自定义安排'} · 计划 v{plan.version}</p></div><span className={`status-badge ${plan.state === 'materialized' ? 'blue' : 'neutral'}`}>{plan.state === 'materialized' ? '已生成任务' : '草稿'}</span><button data-plan-id={plan.plan_id} className="button secondary small" disabled={!project || plan.state === 'draft' && !connection.connected} onClick={() => plan.state === 'materialized' ? setOverview(plan) : setPlanEditor({ initial: plan })}>{plan.state === 'materialized' ? '查看任务进展' : '继续编辑'}<ArrowRight size={14}/></button></article>)}</div>}</section>
    <section className="customization-section">
      <div className="customization-section-heading"><h2>可复用模板 <span>{project ? templates.length : '待读取'}</span></h2></div>
      {reading && !project ? <p className="inline-loading">正在读取模板…</p>
        : !project ? <p className="customization-empty">模板尚未读到，请恢复连接后刷新。</p>
        : !templates.length ? <EmptyState compact icon={<BookOpen size={24}/>} title="还没有可复用模板" action={<button className="button secondary" disabled={!connection.connected} onClick={() => setTemplateEditor({})}>创建第一个模板</button>}/>
        : !visibleTemplates.length ? <p className="customization-empty">没有匹配的模板。</p>
        : <div className="template-library">{visibleTemplates.map(template => <article key={template.template_id}>
          <div className="template-card-title"><h3>{template.definition.name}</h3><span className="subtle-label">{template.builtin ? '内置起点' : '个人模板'} · v{template.version}</span></div>
          <p>{template.definition.description}</p>
          <p className="template-facts">{template.definition.roles.length} 个角色 · {template.definition.steps.filter(step => step.review_policy === 'user_required').length} 个人工审核点</p>
          <details className="template-outline"><summary>查看 {template.definition.steps.length} 项工作</summary><ol className="template-step-preview">{template.definition.steps.map(step => <li key={step.step_id}><span>{step.title}</span><small>{step.depends_on.length ? `依赖 ${step.depends_on.length} 项` : '独立安排'}</small></li>)}</ol></details>
          <footer><button className="button secondary small" disabled={!connection.connected || !project} onClick={() => setPlanEditor({ source: template })}>{project?.conversation_id ? '在此对话使用' : '在此项目使用'}<ArrowRight size={14}/></button><IconButton label="复制模板" size="sm" icon={<Copy size={16}/>} disabled={!connection.connected} onClick={() => setCopy(template)}/>{!template.builtin && <IconButton label="编辑模板" size="sm" icon={<PencilLine size={16}/>} disabled={!connection.connected} onClick={() => setTemplateEditor({ initial: template })}/>}</footer>
        </article>)}</div>}
    </section>
    {templateEditor && <TemplateEditor api={api} initial={templateEditor.initial} onClose={() => setTemplateEditor(null)} onSaved={savedTemplate} onFailure={onFailure} {...connection}/>}
    {copy && <CopyTemplateDialog api={api} source={copy} onClose={() => setCopy(null)} onSaved={template => { savedTemplate(template); setCopy(null); setTemplateEditor({ initial: template }); }} onFailure={onFailure} {...connection}/>}
    {planEditor && project && <PlanEditor api={api} project={project} instances={instances} source={planEditor.source} initial={planEditor.initial} onClose={() => setPlanEditor(null)} onSaved={savedPlan} onFailure={onFailure} {...connection}/>}
    {overview && <PlanOverview api={api} projectId={projectId} plan={overview} instances={instances} connected={connection.connected} onClose={() => setOverview(null)} onOpenTask={id => { savedPlanFocus.current = null; setOverview(null); onOpenTask(id); }} onFailure={onFailure}/>}
    <ToastHost fallback/>
  </section>;
}

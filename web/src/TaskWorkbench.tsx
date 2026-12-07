import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import { ArrowDown, ArrowRight, ArrowUpRight, BookOpen, Check, ChevronDown, ChevronRight, CircleDashed, ClipboardList, FolderOpen, Info, Layers3, LockKeyhole, Menu, MessageSquare, Plus, RefreshCw, Search, Settings2, Sparkles, Terminal, WifiOff, X } from 'lucide-react';
import { ApiClient, asApiError, readToken, saveToken, type Action, type ApiError, type CommandResponse, type Requirements, type SessionSummary, type TaskDetail, type TaskStatus, type TaskSummary, type Workspace } from './api';
import { usePushDrivenRefresh } from './events/serviceEventStream';
import { observationLine } from './attemptObservation';
import TaskDetailPanel from './TaskDetailPanel';
import TechnicalDetails from './chat/TechnicalDetails';
import TaskEditor, { type EditorMode } from './TaskEditor';
import TaskExecution from './TaskExecution';
import { Button, EmptyState, IconButton, InlineLoading, Modal, Notice, Prism, STATUS, StatusChip, Tag, TextButton, ToastHost, dismissToast, publishToast } from './ui';
import { useDrawer } from './useDrawer';
import { LabExitButton, LabLifecycleScope, LabRetainedNotice } from './LabLifecycle';
import { useLabActivity, useLabNavigationBlocked } from './labActivity';
import CustomizationWorkbench from './customization/CustomizationWorkbench';
import { ConnectForm, ConnectionScreen, ConnectionState, useLaunchConnection, type Connection } from './shell/Connection';
import { NavigationMenu, NavList, type NavEntry } from './shell/Navigation';
import { displayPath, instanceName, runtimeLabel } from './chat/labels';
import type { AgentInstance } from './chat/types';
import ActivityPicker from './conversations/ActivityPicker';
import { taskListView, type TaskListFilter, type TaskListOrder } from './taskList';
import TaskRow from './TaskRow';
import type { WorkerCard } from './chat/types';
import type { ConfigurationSettingsRequest } from './shell/useConfigurationReturn';
import PageActions from './shell/PageActions';
import type { WorkspaceFileTarget } from './files/types';
import StartupFailureNotice from './execution/StartupFailureNotice';
import { matchingStartupFailure } from './execution/startupFailure';
import { ErrorNotice } from './settings/ErrorNotice';

export type WorkbenchView = 'tasks' | 'sessions' | 'workspace' | 'customization';
type View = WorkbenchView;
const NAV = [{ id: 'tasks' as const, label: '任务管理', icon: ClipboardList }, { id: 'customization' as const, label: '模板与计划', icon: BookOpen }, { id: 'sessions' as const, label: 'Lab 会话', icon: Layers3 }, { id: 'workspace' as const, label: '工作区信息', icon: FolderOpen }];
const TASK_VIEWS: { id: TaskListFilter; label: string }[] = [{ id: 'all', label: '全部' }, { id: 'attention', label: '需处理' }, { id: 'unfinished', label: '未完成' }, { id: 'completed', label: '已完成' }];
const PRESETS: { label: string; caption: string; value: Requirements; icon: typeof Sparkles }[] = [
  { label: '从一个想法开始', caption: '明确问题，整理思路与验证路径', icon: Sparkles, value: { goal: '', work_scope: '梳理研究问题、已有证据与可行的验证方法；本任务不执行实验。', deliverables: ['问题与现有方法的梳理', '可检验的假设与验证方案'], acceptance_criteria: ['关键判断有来源或明确依据', '方案说明所需数据、资源与判断标准'] } },
  { label: '推进已有项目', caption: '限定范围，完成一个具体改进', icon: FolderOpen, value: { goal: '', work_scope: '围绕现有项目中的一个具体问题开展工作，保留无关改动。', deliverables: ['问题分析与改进方案', '与改动对应的检查记录'], acceptance_criteria: ['解决约定的问题且不扩大工作范围', '记录验证结果及仍未解决的问题'] } },
];
const SESSION_STATE = { planned: '待启动', starting: '启动待确认', active: '已登记确认', reconcile: '待核对', closed: '尝试已关闭' } as const;
function mergeTasks(current: TaskSummary[], incoming: TaskSummary[]) {
  const map = new Map(current.map(task => [task.id, task]));
  for (const task of incoming) {
    const old = map.get(task.id);
    if (!old || BigInt(task.version) >= BigInt(old.version)) map.set(task.id, task);
  }
  return [...map.values()].sort((left, right) => left.id < right.id ? -1 : left.id > right.id ? 1 : 0);
}
function newestDetail(current: TaskDetail | null, incoming: TaskDetail) {
  return current?.id === incoming.id && BigInt(current.version) > BigInt(incoming.version) ? current : incoming;
}

type WorkbenchProps = { projectId?: string; projectName?: string; conversationId?: string; conversationName?: string; initialTaskId?: string; initialRunId?: string; embedded?: boolean; visible?: boolean; view?: WorkbenchView; onViewChange?: (view: WorkbenchView) => void; onBackToChat?: () => void; onChooseProject?: () => void; sharedConnection?: { token: string; reconnect: (token: string) => void }; onConfigureChannels?: (request: ConfigurationSettingsRequest) => void; onOpenFile?: (target: WorkspaceFileTarget) => void };
export default function TaskWorkbench(props: WorkbenchProps) {
  const { projectId, conversationId, sharedConnection } = props;
  const [localToken, setToken] = useState(readToken); const token = sharedConnection?.token ?? localToken;
  const api = useMemo(() => new ApiClient(token, undefined, projectId, conversationId), [token, projectId, conversationId]);
  return <LabLifecycleScope api={api} checkOnStart={!!token} onReconnect={value => { saveToken(value); if (sharedConnection) sharedConnection.reconnect(value); else setToken(value); }}><Workbench {...props} api={api} token={token} setToken={setToken}/></LabLifecycleScope>;
}
function Workbench({ projectId, projectName: configuredProjectName, conversationId, conversationName, initialTaskId, initialRunId, embedded = false, visible = true, view: controlledView, onViewChange, onBackToChat, onChooseProject, sharedConnection, api, token, setToken, onConfigureChannels, onOpenFile }: WorkbenchProps & { api: ApiClient; token: string; setToken: (value: string) => void }) {
  const active = useLabActivity(); const activeRef = useRef(active); activeRef.current = active;
  const navigationBlocked = useLabNavigationBlocked();
  const clientRef = useRef(api); clientRef.current = api;
  const [readyApi, setReadyApi] = useState<ApiClient | null>(null);
  const [workspace, setWorkspace] = useState<Workspace | null>(null);
  const workspaceRef = useRef(workspace); workspaceRef.current = workspace;
  const [connection, setConnection] = useState<Connection>(token ? 'connecting' : 'authentication');
  const [connectionMessage, setConnectionMessage] = useState('');
  const [localView, setLocalView] = useState<View>('tasks'); const view = controlledView ?? localView;
  function setView(value: View) { if (onViewChange) onViewChange(value); else setLocalView(value); }
  const viewRef = useRef(view); viewRef.current = view;
  const [sidebarOpen, setSidebarOpen] = useState(false);
  const navigation = useDrawer(sidebarOpen, () => setSidebarOpen(false));
  const [tasks, setTasks] = useState<TaskSummary[]>([]);
  const [after, setAfter] = useState<string | null>(null);
  const taskPages = useRef(1);
  const [search, setSearch] = useState('');
  const [filter, setFilter] = useState<TaskStatus | ''>('');
  const [taskView, setTaskView] = useState<TaskListFilter>('all'); const [taskOrder, setTaskOrder] = useState<TaskListOrder>('attention');
  const [filtersOpen, setFiltersOpen] = useState(false);
  const [scopeHelpOpen, setScopeHelpOpen] = useState(false); const scopeHelpId = useId();
  const taskSearch = useRef<HTMLInputElement>(null); const taskList = useRef<HTMLDivElement>(null);
  const revealTask = useRef<{ api: ApiClient; id: string } | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(initialTaskId ?? null);
  const [materialSource, setMaterialSource] = useState<{ taskId: string; runId: string } | null>(null);
  const selectedRef = useRef(selectedId); selectedRef.current = selectedId;
  const [detail, setDetail] = useState<TaskDetail | null>(null);
  const [detailError, setDetailError] = useState('');
  const [loadingMore, setLoadingMore] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const refreshingClient = useRef<ApiClient | null>(null);
  const [editor, setEditor] = useState<EditorMode | null>(null);
  const [activityPicker, setActivityPicker] = useState(false);
  const [editorProject, setEditorProject] = useState<string | null>(null);
  const [authOpen, setAuthOpen] = useState(false);
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [sessionAfter, setSessionAfter] = useState<string | null>(null);
  const [sessionLoading, setSessionLoading] = useState(false);
  const sessionPages = useRef(1);
  // Instance labels for runs, sessions and coordinators of a project; without a project the raw IDs remain.
  const [instances, setInstances] = useState<AgentInstance[]>([]);
  const [workerRecords, setWorkerRecords] = useState<WorkerCard[]>([]); const [workerError, setWorkerError] = useState('');
  useEffect(() => { if (initialTaskId) { setSelectedId(initialTaskId); setDetailError(''); } }, [initialTaskId, initialRunId]);
  useEffect(() => { setMaterialSource(current => current && current.taskId !== selectedId ? null : current); }, [selectedId]);

  const failure = useCallback((error: ApiError) => {
    if (!activeRef.current) return;
    if (error.status === 401 || error.status === 403) { setConnection('authentication'); setConnectionMessage(error.message); }
    else if (error.status === 0 || error.status >= 500) { setConnection('disconnected'); setConnectionMessage(error.message); }
  }, []);
  const refresh = useCallback(async () => {
    if (!token || !activeRef.current || refreshingClient.current === api) return;
    refreshingClient.current = api; setRefreshing(true);
    try {
      const nextWorkspace = await api.workspace();
      if (!activeRef.current) return;
      let cursor: string | null = null; let items: TaskSummary[] = [];
      for (let page = 0; page < taskPages.current; page++) {
        const result = await api.tasks(cursor); items = mergeTasks(items, result.items); cursor = result.next_after;
        if (!activeRef.current) return;
        if (!cursor) break;
      }
      const selected = selectedRef.current;
      let nextDetail: TaskDetail | null = null;
      if (selected) {
        try { nextDetail = await api.task(selected); }
        catch (error) { if (asApiError(error).status !== 404) throw error; }
      }
      if (!activeRef.current) return;
      let nextSessions: SessionSummary[] | null = null; let nextSessionAfter: string | null = null;
      if (viewRef.current === 'sessions') {
        nextSessions = [];
        for (let page = 0; page < sessionPages.current; page++) {
          const result = await api.sessions(nextSessionAfter); nextSessions.push(...result.items); nextSessionAfter = result.next_after;
          if (!activeRef.current) return;
          if (!nextSessionAfter) break;
        }
      }
      let nextWorkers: WorkerCard[] = []; let nextWorkerError = '';
      if (projectId && nextWorkspace.capabilities.agent_execution) {
        try { nextWorkers = (await api.workers(projectId)).items; }
        catch (error) { const next = asApiError(error); if (next.status === 401 || next.status === 403) throw next; nextWorkerError = next.message; }
      }
      if (clientRef.current !== api || !activeRef.current) return;
      const changedWorkspace = workspaceRef.current && (workspaceRef.current.project_id !== nextWorkspace.project_id || workspaceRef.current.workspace !== nextWorkspace.workspace || workspaceRef.current.conversation_id !== nextWorkspace.conversation_id);
      setWorkspace(nextWorkspace); setAfter(cursor); setTasks(current => changedWorkspace ? items : mergeTasks(current, items));
      if (changedWorkspace) { setSelectedId(null); setDetail(null); setSessions([]); taskPages.current = 1; sessionPages.current = 1; }
      else if (nextDetail && selectedRef.current === nextDetail.id) { const snapshot = nextDetail; setDetail(current => newestDetail(current, snapshot)); setDetailError(''); }
      if (nextSessions) { setSessions(nextSessions); setSessionAfter(nextSessionAfter); }
      setWorkerRecords(nextWorkers); setWorkerError(nextWorkerError);
      setReadyApi(api); setConnection('connected'); setConnectionMessage(''); setAuthOpen(false);
    } catch (error) { if (clientRef.current === api && activeRef.current) { const next = asApiError(error); failure(next); if (next.status < 500 && next.status !== 0 && next.status !== 401 && next.status !== 403) { setConnection('disconnected'); setConnectionMessage(next.message); } } }
    finally { if (refreshingClient.current === api) { refreshingClient.current = null; setRefreshing(false); } }
  }, [api, token, projectId, failure]);

  usePushDrivenRefresh({
    enabled: active && visible,
    scopeKey: refresh,
    onRefresh: refresh,
    topics: ['conversation', 'projects'],
    match: (topic, payload) => {
      if (topic === 'resync' || !projectId) return true;
      if (topic === 'conversation') return (payload as { project_id: string }).project_id === projectId;
      if (topic === 'projects') {
        const target = (payload as { project_id?: string }).project_id;
        return !target || target === projectId;
      }
      return false;
    },
    debounceMs: 800,
    liveFallbackMs: 45_000,
    fallbackMs: 15_000,
  });
  useEffect(() => {
    if (!projectId || !token || !active || !visible) return;
    let alive = true;
    // Labels only: a failed read keeps showing instance IDs and is reported by the next authoritative refresh.
    api.instances(projectId).then(page => { if (alive) setInstances(page.items); }).catch(() => undefined);
    return () => { alive = false; };
  }, [api, projectId, token, active, visible]);
  useEffect(() => {
    if (!selectedId || !active || !visible) return;
    let alive = true; setDetailError('');
    api.task(selectedId).then(task => { if (alive) setDetail(current => newestDetail(current, task)); })
      .catch(error => { if (alive) { const next = asApiError(error); setDetailError(next.message); failure(next); } });
    return () => { alive = false; };
  }, [api, selectedId, failure, active, visible]);
  useEffect(() => {
    if (view !== 'sessions' || !token || !active || !visible) return;
    let alive = true; setSessionLoading(true);
    api.sessions().then(page => { if (alive) { setSessions(page.items); setSessionAfter(page.next_after); sessionPages.current = 1; } })
      .catch(error => { if (alive) failure(asApiError(error)); })
      .finally(() => { if (alive) setSessionLoading(false); });
    return () => { alive = false; };
  }, [api, view, token, failure, active, visible]);
  useEffect(() => {
    if (navigationBlocked) dismissToast('task-workbench-saved');
  }, [navigationBlocked]);

  function reconnect(next: string) {
    saveToken(next); setConnection(next ? 'connecting' : 'authentication'); setConnectionMessage('');
    if (sharedConnection) sharedConnection.reconnect(next);
    if (next === token && next) void refresh(); else if (!sharedConnection) setToken(next);
  }
  useLaunchConnection(reconnect, !sharedConnection);
  function workspaceKey(value: Workspace) { return JSON.stringify([value.project_id, value.workspace, value.conversation_id ?? 'default']); }
  function openEditor(next: EditorMode) { dismissToast('task-workbench-saved'); setEditorProject(workspaceKey(workspace!)); setEditor(next); }
  function notifySaved(message: string) { publishToast({ id: 'task-workbench-saved', message, tone: 'success', durationMs: 6000 }); }
  function saved(response: CommandResponse, message?: string) {
    setTasks(current => mergeTasks(current, [response.task])); setDetail(current => newestDetail(current, response.task)); setSelectedId(response.task.id); setView('tasks'); setEditor(null);
    notifySaved(message ?? (editor?.kind === 'create' ? '任务已创建' : editor?.kind === 'revise' ? `新修订 r${response.task.current_revision.number} 已保存` : '操作已保存'));
  }
  async function moreTasks() {
    if (!after || loadingMore) return;
    setLoadingMore(true);
    try { const page = await api.tasks(after); if (clientRef.current === api) { setTasks(current => mergeTasks(current, page.items)); setAfter(page.next_after); taskPages.current += 1; } }
    catch (error) { failure(asApiError(error)); }
    finally { setLoadingMore(false); }
  }
  async function moreSessions() {
    if (!sessionAfter || sessionLoading) return;
    setSessionLoading(true);
    try { const page = await api.sessions(sessionAfter); if (clientRef.current === api) { setSessions(current => [...current, ...page.items]); setSessionAfter(page.next_after); sessionPages.current += 1; } }
    catch (error) { failure(asApiError(error)); }
    finally { setSessionLoading(false); }
  }
  function taskAction(action: Action) {
    if (!detail || detail.id !== selectedId) return;
    openEditor(action === 'revise' ? { kind: 'revise', task: detail } : { kind: 'control', task: detail, action });
  }
  const connected = active && connection === 'connected' && readyApi === api;
  const { items: visibleTasks, counts } = taskListView(tasks, { search, status: filter, filter: taskView, order: taskOrder });
  const projectName = configuredProjectName ?? workspace?.workspace.split(/[\\/]/).filter(Boolean).at(-1) ?? workspace?.project_id ?? '本地工作区';
  function clearTaskFilters() { setSearch(''); setFilter(''); setTaskView('all'); taskSearch.current?.focus(); }
  function showCurrentTask() {
    if (!selectedId || !tasks.some(task => task.id === selectedId)) return;
    revealTask.current = { api, id: selectedId }; setSearch(''); setFilter(''); setTaskView('all');
  }
  useEffect(() => {
    const target = revealTask.current;
    if (!target) return;
    if (target.api !== api || target.id !== selectedId || !active || view !== 'tasks') { revealTask.current = null; return; }
    const row = [...taskList.current?.querySelectorAll<HTMLButtonElement>('[data-task-id]') ?? []].find(item => item.dataset.taskId === target.id);
    if (!row) return;
    revealTask.current = null; row.focus({ preventScroll: true }); row.scrollIntoView({ block: 'nearest' });
  }, [api, selectedId, active, view, search, filter, taskView, tasks]);

  if (!workspace) return embedded ? <section className="task-load-state" aria-label="正在读取任务工作台">{connection === 'connecting' || refreshing ? <InlineLoading>正在读取本对话的任务…</InlineLoading> : <><ErrorNotice tone="warning" summary={!connectionMessage ? '连接后可查看任务。' : connection === 'authentication' ? '连接密钥已失效，请重新连接。' : '无法连接本地服务，请检查后重试。'} detail={connectionMessage}/><ConnectForm busy={refreshing} error={connectionMessage} onConnect={reconnect}/>{token && <Button onClick={() => void refresh()}>重新检查已有连接</Button>}</>}</section> : <ConnectionScreen busy={connection === 'connecting' || refreshing} error={connectionMessage} description="把目标留在眼前，让协作持续向前。" onConnect={reconnect} onRetry={token ? () => void refresh() : undefined}/>;
  const nav: NavEntry[] = [
    ...(onBackToChat ? [{ id: 'chat', label: '返回主聊天', icon: MessageSquare, onSelect: onBackToChat }] : []),
    ...NAV.map(({ id, label, icon }) => ({ id, label, icon, active: view === id, disabled: navigationBlocked, onSelect: () => { setView(id); setSidebarOpen(false); } })),
    ...(onChooseProject ? [{ id: 'projects', label: '选择项目', icon: FolderOpen, onSelect: onChooseProject }] : []),
  ];
  const WorkArea = embedded ? 'div' : 'main';
  const taskScopeHelp = workspace.capabilities.agent_execution
    ? conversationId ? '任务与运行属于当前对话；同项目共享目录。' : '任务与运行属于当前项目；协作反馈在主聊天查看。'
    : '原生 Agent 执行尚未接入。';
  return <div className={embedded ? 'task-embedded' : 'app-shell'}>
    {!embedded && <>
    {sidebarOpen && <button className="sidebar-scrim" aria-label="收起导航" tabIndex={-1} onClick={() => setSidebarOpen(false)}/>}
    <aside ref={navigation.panel} inert={navigation.hidden} aria-hidden={navigation.hidden || undefined} className={`sidebar ${sidebarOpen ? 'open' : ''}`} aria-label="主导航"><div className="brand"><Prism/><span>PrismLab<small>RESEARCH WORKSPACE</small></span><IconButton className="mobile-close" label="收起导航" icon={<X size={16}/>} onClick={() => setSidebarOpen(false)}/></div>
      <div className="sidebar-project" title={displayPath(workspace.workspace)}><span className="project-avatar">{projectName.slice(0, 1).toUpperCase()}</span><div><strong>{projectName}</strong><span>{conversationName ?? workspace.conversation_name ?? '本地工作区'}</span></div><LockKeyhole size={14} aria-hidden/></div>
      <Button variant="primary" className="sidebar-create" icon={<Plus size={14}/>} onClick={() => { openEditor({ kind: 'create' }); setSidebarOpen(false); }} disabled={!connected}>新建任务</Button>
      <div className="nav-caption">工作台</div><NavList items={nav}/>
      <div className="sidebar-bottom"><span className="local-indicator"/>本地优先 · 独立持久保存<div>PrismLab <span>Web 预览版</span></div></div>
    </aside></>}
    <div className={embedded ? 'task-content-shell' : 'main-shell'}>{!embedded && <header className="topbar"><div className="breadcrumb"><button ref={navigation.trigger} className="icon-button mobile-menu" aria-label="展开导航" aria-expanded={sidebarOpen} onClick={() => setSidebarOpen(true)}><Menu size={16}/></button><FolderOpen size={15}/><span title={displayPath(workspace.workspace)}>{projectName}</span><ChevronRight size={13}/><strong>{NAV.find(item => item.id === view)!.label}</strong></div><div className="topbar-actions"><ConnectionState connection={connection} active={active}/><LabExitButton/></div></header>}
      {!embedded && <LabRetainedNotice/>}
      {active && !connected && <div className="connection-banner" role="status"><WifiOff size={14}/><span>{connection === 'authentication' ? '连接密钥已失效，请重新连接。' : connection === 'connecting' ? '正在重新连接，未提交内容会保留。' : '本地服务连接中断，当前内容已保留。'}</span>{connection === 'authentication' && !editor ? <TextButton onClick={() => setAuthOpen(true)}>重新连接 <ArrowRight size={14}/></TextButton> : <TextButton disabled={refreshing} onClick={() => void refresh()}>重新检查</TextButton>}</div>}
      <WorkArea className={`work-area ${view === 'tasks' ? 'task-workspace' : ''} ${view === 'tasks' && selectedId ? 'with-detail' : view === 'tasks' && tasks.length > 0 ? 'with-empty-detail' : ''}`}>
        {view === 'customization' && <CustomizationWorkbench api={api} projectId={projectId ?? workspace.project_id} connected={connected} authenticationRequired={connection === 'authentication'} onReconnect={reconnect} onRefresh={refresh} onTasksChanged={refresh} onFailure={failure} onOpenTask={id => { setView('tasks'); setSelectedId(id); }}/>}
        {view === 'tasks' && <header className="task-workspace-heading"><div><h1 className={embedded ? 'sr-only' : undefined}>任务管理</h1>{!embedded && <p>{conversationName ?? projectName}</p>}</div><PageActions><div className="task-heading-actions"><IconButton size="sm" label="刷新工作区" icon={<RefreshCw size={16}/>} busy={refreshing} disabled={refreshing || !active} onClick={() => void refresh()}/><div className="task-create-actions"><Button size="sm" className="heading-create" icon={<Plus size={14}/>} disabled={!connected} onClick={() => openEditor({ kind: 'create' })}>新建任务</Button><NavigationMenu label="其他任务起点" icon={<ChevronDown size={16}/>} disabled={!connected}><button type="button" onClick={() => setActivityPicker(true)}><Sparkles size={14}/>从活动开始</button></NavigationMenu></div></div></PageActions></header>}
        {view === 'tasks' && <section className="tasks-area task-master" aria-label="任务管理">
          {(tasks.length > 0 || !!search || !!filter) && <>
          <div className="task-toolbar"><label className="search-box"><Search size={16}/><input ref={taskSearch} aria-label="搜索已载入的任务" placeholder="搜索任务目标或范围" value={search} onChange={event => setSearch(event.target.value)}/>{search && <IconButton label="清空搜索" icon={<X size={16}/>} onClick={() => { setSearch(''); taskSearch.current?.focus(); }}/>}</label><Button size="sm" variant="quiet" className="px-2" icon={<Settings2 size={14}/>} aria-label="筛选与排序" aria-expanded={filtersOpen} aria-controls="task-advanced-filters" onClick={() => setFiltersOpen(value => !value)}>筛选{(filter || taskOrder !== 'attention') && <span aria-hidden="true">·</span>}</Button></div>
          {filtersOpen && <div className="task-advanced-filters" id="task-advanced-filters" role="group" aria-label="精确筛选与排序"><label className="field">任务状态<select aria-label="按任务状态筛选" value={filter} onChange={event => { setFilter(event.target.value as TaskStatus | ''); setTaskView('all'); }}><option value="">全部状态</option>{Object.entries(STATUS).map(([value, item]) => <option key={value} value={value}>{item.label}</option>)}</select></label><label className="field">排序<select aria-label="任务排序" value={taskOrder} onChange={event => setTaskOrder(event.target.value as TaskListOrder)}><option value="attention">需处理优先</option><option value="name">按名称排序</option></select></label></div>}
          <div className="segmented task-filters" role="group" aria-label="已载入任务概况">{TASK_VIEWS.map(item => <button type="button" key={item.id} aria-pressed={taskView === item.id && !filter} onClick={() => { setTaskView(item.id); setFilter(''); }}><span>{item.label}</span>{counts[item.id] > 0 && <strong className="tabular-nums">{counts[item.id]}</strong>}</button>)}</div>
          <div className="list-caption tabular-nums"><span>{search || filter || taskView !== 'all' ? `匹配 ${visibleTasks.length} 项 · ` : ''}已载入 {tasks.length} 项{after && <span> · 还有更多任务</span>}</span><div className="list-caption-end">{(filter || taskOrder !== 'attention') && <span>{[filter ? STATUS[filter].label : '', taskOrder !== 'attention' ? '按名称排序' : ''].filter(Boolean).join(' · ')}</span>}<IconButton size="sm" className="task-scope-hint" label="查看任务归属说明" aria-expanded={scopeHelpOpen} aria-pressed={scopeHelpOpen} aria-controls={scopeHelpOpen ? scopeHelpId : undefined} onClick={() => setScopeHelpOpen(open => !open)} icon={<Info size={16}/>}/></div></div>
          {scopeHelpOpen && <div id={scopeHelpId} className="task-scope-notice"><Notice tone="info" compact role="status">{taskScopeHelp}</Notice></div>}
          </>}
          {selectedId && !visibleTasks.some(task => task.id === selectedId) && <div className="task-filter-context"><span role="status">{tasks.some(task => task.id === selectedId) ? '当前任务被筛选隐藏。' : '当前任务不在已载入列表中。'}</span>{tasks.some(task => task.id === selectedId) && <Button size="sm" variant="quiet" onClick={showCurrentTask}>在列表中显示</Button>}</div>}
          {workerError && <ErrorNotice tone="warning" compact summary="执行摘要没有载入，请重试。" detail={workerError} action={<TextButton disabled={refreshing || !active} onClick={() => void refresh()}>重新读取</TextButton>}/>}
          {tasks.length === 0 ? <div className="task-empty"><span className="task-empty-emblem" aria-hidden="true"><ClipboardList size={22}/></span><h2>从一个清晰的任务开始</h2><div className="preset-list">{PRESETS.map(({ label, caption, value, icon: Icon }) => <button type="button" key={label} disabled={!connected} className="preset" onClick={() => openEditor({ kind: 'create', preset: value })}><span className="preset-icon" aria-hidden="true"><Icon size={16}/></span><span className="preset-copy"><strong>{label}</strong><small>{caption}</small></span><ArrowUpRight size={16} className="preset-arrow" aria-hidden="true"/></button>)}</div>{!search && !filter && <div className="task-empty-scope"><IconButton size="sm" className="task-scope-hint" label="查看任务归属说明" aria-expanded={scopeHelpOpen} aria-pressed={scopeHelpOpen} aria-controls={scopeHelpOpen ? scopeHelpId : undefined} onClick={() => setScopeHelpOpen(open => !open)} icon={<Info size={16}/>}/>{scopeHelpOpen && <div id={scopeHelpId} className="task-scope-notice"><Notice tone="info" compact role="status">{taskScopeHelp}</Notice></div>}</div>}</div>
            : visibleTasks.length === 0 ? <div className="section-empty search-empty"><Search size={28}/><h2>{after ? '已载入任务中没有匹配项' : '没有匹配的任务'}</h2><Button onClick={clearTaskFilters}>清除筛选</Button></div>
            : <div ref={taskList} className="task-list">{visibleTasks.map(task => <TaskRow key={task.id} task={task} worker={workerRecords.find(item => item.task_id === task.id)} instances={instances} selected={task.id === selectedId} onSelect={() => setSelectedId(task.id)}/>)}</div>}
          {after && <div className="load-more"><Button busy={loadingMore} icon={<ArrowDown size={14}/>} onClick={() => void moreTasks()} disabled={loadingMore || !connected}>加载更多任务</Button></div>}
        </section>}
        {view === 'tasks' && selectedId && (detail?.id === selectedId ? <TaskDetailPanel key={selectedId} task={detail} api={api} projectId={projectId} initialRunId={selectedId === initialTaskId ? initialRunId : undefined} initialMaterialRunId={materialSource?.taskId === selectedId ? materialSource.runId : undefined} onOpenFile={onOpenFile} onOpenRun={(taskId, runId) => { setMaterialSource({ taskId, runId }); setSelectedId(taskId); }} instances={instances} connected={connected} onClose={() => setSelectedId(null)} onAction={taskAction} onFailure={failure} onOpenTask={setSelectedId} onTaskSaved={next => { setTasks(current => mergeTasks(current, [next])); setDetail(current => newestDetail(current, next)); notifySaved('追加预算授权已保存'); }} execution={projectId && <TaskExecution onConfigureChannels={onConfigureChannels} api={api} projectId={projectId} task={detail} instances={instances} connected={connected} onSaved={(response, action) => { saved(response, action === 'deliver_revision' ? '新修订已授权并排队，送达与采用状态见运行记录' : action === 'dispatch' ? '当前修订已派发' : '验收结论已保存'); void refresh(); }} onGovernanceSaved={(response, kind) => { saved(response, { policy: '执行设置已保存', side_effect_check: '副作用核对已保存', authorization_revoke: '未派发授权已撤回，请重新预览派发' }[kind]); void refresh(); }} onFailure={failure}/>}/>
          : <aside id="task-detail" className="detail-panel task-inspector detail-loading" aria-label="任务详情"><IconButton label="关闭任务详情" icon={<X size={16}/>} onClick={() => setSelectedId(null)}/>{detailError ? <ErrorNotice tone="error" summary="任务详情没有载入，请重试。" detail={detailError}/> : <InlineLoading>正在读取任务…</InlineLoading>}</aside>)}
        {view === 'tasks' && !selectedId && tasks.length > 0 && <section className="detail-panel task-inspector task-inspector-empty" aria-label="未选择任务说明">
          <div className="task-empty-guidance">
            <span className="task-empty-emblem" aria-hidden="true"><ClipboardList size={22}/></span>
            <h2>选择任务查看详情</h2>
            <dl className="task-empty-metrics tabular-nums">
              <div><dt>已载入</dt><dd>{tasks.length}</dd></div>
              <div><dt>需处理</dt><dd data-attention={counts.attention > 0 ? 'true' : undefined}>{counts.attention}</dd></div>
              <div><dt>未完成</dt><dd>{counts.unfinished}</dd></div>
              <div><dt>已完成</dt><dd>{counts.completed}</dd></div>
            </dl>
            {visibleTasks.length > 0 && <Button size="sm" variant="secondary" icon={<ArrowRight size={14}/>} onClick={() => setSelectedId(visibleTasks[0].id)}>{counts.attention > 0 && taskOrder === 'attention' ? '打开首项需处理任务' : '打开首项任务'}</Button>}
          </div>
        </section>}
        {view === 'sessions' && <section className="page-content"><header className="page-header"><div className="page-header-text"><h1 className={embedded ? 'sr-only' : undefined}>Lab 会话</h1></div><PageActions><IconButton label="刷新工作区" icon={<RefreshCw size={16}/>} busy={refreshing} disabled={refreshing || !active} onClick={() => void refresh()}/></PageActions></header><div className="section-information"><Info size={16}/><p>“已登记确认”记录会话身份；进程是否在线请查看对话或运行状态。</p></div>{sessions.length > 0 && <div className="list-caption"><span>已载入 {sessions.length} 个会话</span></div>}
          {sessionLoading && sessions.length === 0 ? <InlineLoading>正在读取会话…</InlineLoading> : sessions.length === 0 ? <EmptyState icon={<Layers3 size={20}/>} title="还没有 Lab 会话" headingLevel={2} compact/>
            : <div className="session-list">{sessions.map(session => {
              const startup = matchingStartupFailure(session.current_attempt.startup_failure, session.current_attempt.id);
              return <article className="session-item" key={session.session_id}><div className="session-icon"><Terminal size={18}/></div><div className="session-main"><header><h3>{instanceName(instances, session.instance_id)}</h3><StatusChip dot tone={startup ? 'red' : session.current_attempt.state === 'reconcile' ? 'amber' : 'neutral'}>{startup ? `启动失败 · ${SESSION_STATE[session.current_attempt.state]}` : SESSION_STATE[session.current_attempt.state]}</StatusChip></header><p>{runtimeLabel(session.runtime)} <span>{session.runtime_version}</span></p><TechnicalDetails values={{ '会话 ID': session.session_id, '助手 ID': session.instance_id }}/><dl><div><dt>原生身份</dt><dd>{session.native_confirmed ? '已确认' : '未确认'}</dd></div><div><dt>当前尝试</dt><dd>{session.current_attempt.kind === 'creation' ? '创建' : '恢复'} · 共 {session.attempt_count} 次</dd></div><div><dt>渠道 · 模型</dt><dd>{observationLine(session.current_attempt.observation)}</dd></div><div><dt>记录版本</dt><dd>{session.version}</dd></div></dl><StartupFailureNotice failure={startup}/>{session.current_attempt.run_binding && <TextButton onClick={() => { setView('tasks'); setSelectedId(session.current_attempt.run_binding!.task); }}>查看关联任务 · r{session.current_attempt.run_binding.revision}<ArrowRight size={14}/></TextButton>}</div></article>;
            })}</div>}
          {sessionAfter && <div className="load-more"><Button disabled={!connected || sessionLoading} busy={sessionLoading} onClick={() => void moreSessions()}>加载更多会话 <ArrowDown size={14}/></Button></div>}</section>}
        {view === 'workspace' && <section className="page-content workspace-page"><header className="page-header"><div className="page-header-text"><h1 className={embedded ? 'sr-only' : undefined}>工作区信息</h1></div><PageActions><IconButton label="刷新工作区" icon={<RefreshCw size={16}/>} busy={refreshing} disabled={refreshing || !active} onClick={() => void refresh()}/></PageActions></header><div className="workspace-identity"><div className="large-folder"><FolderOpen size={26}/></div><div><h2>{projectName}</h2><span>本地工作区</span></div></div><dl className="workspace-facts"><div><dt>工作目录</dt><dd><code>{displayPath(workspace.workspace)}</code></dd></div><div><dt>项目标识</dt><dd><code>{workspace.project_id}</code></dd></div><div><dt>存储与访问</dt><dd>任务和历史由本地服务持久保存；当前页面通过本次启动密钥访问。</dd></div></dl>
          <section className="capabilities"><h2>当前可用能力</h2><div><Check size={14}/><span><strong>任务工作台</strong></span><Tag tone="available">已接入</Tag></div>
            <div><CircleDashed size={14}/><span><strong>原生 Agent 执行</strong></span><Tag tone={workspace.capabilities.agent_execution ? 'available' : undefined}>{workspace.capabilities.agent_execution ? '项目协作入口' : '尚未接入'}</Tag></div>
            <div><CircleDashed size={14}/><span><strong>主控对话</strong></span><Tag tone={workspace.capabilities.coordinator_chat ? 'available' : undefined}>{workspace.capabilities.coordinator_chat ? '项目协作入口' : '尚未接入'}</Tag></div>
          </section></section>}
      </WorkArea>
    </div>
    <ToastHost fallback/>
    {activityPicker && <ActivityPicker onClose={() => setActivityPicker(false)} onSelect={preset => { setActivityPicker(false); openEditor({ kind: 'create', preset }); }}/>}
    {editor && <TaskEditor mode={editor} api={api} connected={connected && editorProject === workspaceKey(workspace)} workspaceChanged={editorProject !== workspaceKey(workspace)} authenticationRequired={connection === 'authentication'} onClose={() => setEditor(null)} onSaved={saved} onFailure={failure} onRefresh={refresh} onReconnect={reconnect}/>}
    {authOpen && !editor && <Modal title="重新连接工作区" onClose={() => setAuthOpen(false)}><ConnectForm busy={refreshing} error={connectionMessage} onConnect={reconnect}/></Modal>}
  </div>;
}

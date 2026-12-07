import { useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { ArrowRight, ChevronDown, CircleDashed, ClipboardList, FileCheck2, GitBranch, History, Pause, Play, RotateCcw, Square, X } from 'lucide-react';
import { ApiClient, asApiError, type Action, type ApiError, type Audit, type Run, type TaskDetail } from './api';
import { Button, EmptyState, IconButton, InlineLoading, Notice, RequirementView, StatusBadge, StatusChip, Tag, type ChipTone } from './ui';
import { isHintDismissal } from './ui/Hint';
import RunRevisionFacts from './RunRevisionFacts';
import SubmissionHistory from './SubmissionHistory';
import { useLabActivity } from './labActivity';
import { RunConfiguration, TaskSourceFacts } from './customization/TaskConfiguration';
import { TaskCoordinatorHistory } from './chat/CoordinatorHistory';
import { instanceName } from './chat/labels';
import { runName } from './chat/taskPresentation';
import TechnicalDetails from './chat/TechnicalDetails';
import type { AgentInstance } from './chat/types';
import TaskMaterialsSection from './materials/TaskMaterials';
import { useDrawer } from './useDrawer';
import AgentAvatar from './chat/AgentAvatar';
import { useLatest } from './chat/useCommand';
import TaskChanges from './changes/TaskChanges';
import type { WorkspaceFileTarget } from './files/types';
import { RunPriceFacts } from './pricing/UsagePriceFacts';
import StartupFailureNotice from './execution/StartupFailureNotice';
import { runStartupFailure, startupFailureTitle } from './execution/startupFailure';
import IndependentReviewPanel from './reviews/IndependentReviewPanel';
import { ErrorNotice } from './settings/ErrorNotice';

type Tab = 'overview' | 'revisions' | 'runs' | 'submissions' | 'activity' | 'materials' | 'changes';
type TabGroup = Exclude<Tab, 'activity' | 'materials' | 'changes'>;
const tabGroup = (tab: Tab): TabGroup => tab === 'materials' ? 'submissions' : tab === 'activity' ? 'revisions' : tab === 'changes' ? 'runs' : tab;
const TABS: { id: TabGroup; label: string; icon: typeof ClipboardList }[] = [
  { id: 'overview', label: '任务', icon: ClipboardList },
  { id: 'runs', label: '运行', icon: CircleDashed },
  { id: 'submissions', label: '交付', icon: FileCheck2 },
  { id: 'revisions', label: '历史', icon: History },
];
const GUIDANCE = {
  awaiting_authorization: '核对目标与完成标准后批准。',
  pending_execution: '派发后会创建新的运行。',
  running: '如需调整要求，请修订。',
  awaiting_review: '核对产物与检查后验收。',
  completed: '后续工作可重新打开或另建任务。',
  needs_attention: '请核对运行状态与已有产物。',
  paused: '恢复后不会自动启动 Agent。',
  cancelled: '历史运行与提交仍可查看。',
} as const;
const ACTIONS = { revise: { label: '修订要求', icon: GitBranch }, pause: { label: '暂停', icon: Pause }, resume: { label: '恢复', icon: Play }, cancel: { label: '取消任务', icon: Square }, reopen: { label: '重新打开', icon: RotateCcw } };
const OPERATIONS: Record<string, string> = {
  create: '创建任务', revise: '修订要求', pause: '暂停任务', resume: '恢复任务', cancel: '取消任务', reopen: '重新打开任务',
  Create: '创建任务', Revise: '修订要求', Pause: '暂停任务', Resume: '恢复任务', Cancel: '取消任务', Reopen: '重新打开任务',
  authorize: '批准执行', dispatch: '派发运行', fact: '登记事实', accept: '验收通过', reject: '要求返工',
};
const EXIT = { succeeded: '正常退出', failed: '失败退出', interrupted: '执行中断' } as const;

function runChipState(run: Run, hasStartupFailure: boolean): { label: string; tone: ChipTone } {
  if (run.withdrawal) return { label: '已撤回', tone: 'amber' };
  if (hasStartupFailure) return { label: '启动失败', tone: 'red' };
  if (run.exit === 'failed') return { label: '运行失败', tone: 'red' };
  if (run.exit === 'interrupted') return { label: '已中断', tone: 'amber' };
  if (run.exit === 'succeeded') return { label: '已结束', tone: 'neutral' };
  if (run.started) return { label: '执行中', tone: 'teal' };
  if (run.delivered) return { label: '待开工', tone: 'neutral' };
  return { label: '待送达', tone: 'muted' };
}

function isEditableTarget(target: EventTarget | null): boolean {
  const node = target instanceof Element ? target : document.activeElement;
  if (!node) return false;
  if (node instanceof HTMLElement && node.isContentEditable) return true;
  return !!node.closest('input, textarea, select, [contenteditable=""], [contenteditable="true"], [contenteditable="plaintext-only"]');
}

export default function TaskDetailPanel({ task, api, connected, onClose, onAction, onFailure, execution, onTaskSaved, onOpenTask, instances = [], projectId, initialMaterialRunId, initialRunId, onOpenRun, onInspectRun, inDialog = false, embedded = false, visible = true, onPendingChange, onOpenFile, onReferenceFile }: {
  task: TaskDetail; api: ApiClient; connected: boolean; onClose: () => void;
  onAction: (action: Action) => void; onFailure: (error: ApiError) => void; execution?: ReactNode;
  onTaskSaved?: (task: TaskDetail) => void; onOpenTask?: (id: string) => void; instances?: AgentInstance[];
  projectId?: string; initialMaterialRunId?: string; initialRunId?: string; onOpenRun?: (taskId: string, runId: string) => void;
  /** The material-source callback above keeps its original meaning; this opens one Run's conversation. */
  onInspectRun?: (runId: string) => void; inDialog?: boolean;
  embedded?: boolean; visible?: boolean; onPendingChange?: (pending: boolean) => void;
  onOpenFile?: (target: WorkspaceFileTarget) => void; onReferenceFile?: (target: WorkspaceFileTarget) => string | void;
}) {
  const labActive = useLabActivity();
  const pendingRef = useRef(false);
  const drawer = useDrawer(!inDialog, () => { if (!pendingRef.current) onClose(); }, '(max-width: 1030px)');
  const tabId = useId();
  const [tab, setTab] = useState<Tab>(initialRunId ? 'runs' : projectId && initialMaterialRunId ? 'materials' : 'overview');
  const [selectedRun, setSelectedRun] = useState(initialRunId ?? '');
  const shownRuns = selectedRun ? task.runs.filter(run => run.id === selectedRun) : task.runs;
  const [materialRunId, setMaterialRunId] = useState<string | null>(initialMaterialRunId ?? task.runs.at(-1)?.id ?? null);
  const previousRunCount = useRef(task.runs.length);
  const group = tabGroup(tab);
  const groupViews = useRef<Record<TabGroup, Tab>>({ overview: 'overview', runs: 'runs', submissions: projectId && initialMaterialRunId ? 'materials' : 'submissions', revisions: 'revisions' });
  const views: { id: Tab; label: string }[] = group === 'submissions' && projectId ? [{ id: 'submissions', label: '提交与验收' }, { id: 'materials', label: '资料与成果' }] : group === 'revisions' ? [{ id: 'revisions', label: '要求修订' }, { id: 'activity', label: '任务活动' }] : group === 'runs' ? [{ id: 'runs', label: '运行事实' }, { id: 'changes', label: '改动' }] : [];
  const latestRun = task.runs.at(-1);
  const latestStartup = runStartupFailure(latestRun);
  const currentAcceptance = task.reviews?.find(item => item.id === task.current_acceptance_id);
  const candidate = task.submissions.find(item => item.id === task.current_review_candidate_id && item.id !== currentAcceptance?.submission_id);
  const bodyRef = useRef<HTMLDivElement>(null);
  const positions = useRef<Partial<Record<Tab, number>>>({});
  useLayoutEffect(() => { if (visible && bodyRef.current) bodyRef.current.scrollTop = positions.current[tab] ?? 0; }, [tab, visible]);
  const [requirementsOpen, setRequirementsOpen] = useState(false);
  const requirementsRef = useRef<HTMLElement>(null); const focusRequirements = useRef(false);
  useLayoutEffect(() => {
    if (tab !== 'overview' || !focusRequirements.current || !requirementsRef.current || !bodyRef.current) return;
    focusRequirements.current = false;
    bodyRef.current.scrollTop = requirementsRef.current.offsetTop - bodyRef.current.offsetTop;
    requirementsRef.current.focus({ preventScroll: true });
  }, [tab, requirementsOpen]);
  const [audit, setAudit] = useState<Audit[]>([]);
  const [after, setAfter] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [pendingChildren, setPendingChildren] = useState<Set<string>>(() => new Set());
  const pending = pendingChildren.size > 0; pendingRef.current = pending; const pendingChange = useLatest(onPendingChange);
  useEffect(() => { pendingChange.current?.(pending); return () => pendingChange.current?.(false); }, [pending, pendingChange]);
  function childPending(key: string, value: boolean) {
    setPendingChildren(current => { if (current.has(key) === value) return current; const next = new Set(current); if (value) next.add(key); else next.delete(key); return next; });
  }
  const closeRef = useRef<HTMLButtonElement>(null);
  const opener = useRef(document.activeElement as HTMLElement | null);
  useEffect(() => {
    if (inDialog) return;
    const previous = opener.current;
    closeRef.current?.focus();
    return () => {
      // Saving a new task may remove its opening form; return to that task's row instead of the document body.
      const target = previous?.isConnected && previous !== document.body && !previous.closest('#task-detail') ? previous
        : [...document.querySelectorAll<HTMLElement>('[data-task-id]')].find(row => row.dataset.taskId === task.id);
      target?.focus();
    };
  }, []);
  useEffect(() => { if (initialMaterialRunId && projectId) { setMaterialRunId(initialMaterialRunId); switchTab('materials', false); } }, [initialMaterialRunId, projectId]);
  useEffect(() => { if (initialRunId) { setSelectedRun(initialRunId); switchTab('runs', false); } }, [initialRunId]);
  useEffect(() => { if (previousRunCount.current === 0 && task.runs.length && !materialRunId) setMaterialRunId(task.runs.at(-1)!.id); previousRunCount.current = task.runs.length; }, [materialRunId, task.runs]);
  useEffect(() => {
    if (tab !== 'activity' || !labActive || !visible) return;
    let active = true; setLoading(true); setError('');
    api.audit(task.id).then(page => { if (active) { setAudit(page.items); setAfter(page.next_after); } })
      .catch(failure => { if (active) { const next = asApiError(failure); setError(next.message); onFailure(next); } })
      .finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [api, task.id, task.version, tab, onFailure, labActive, visible]);
  async function loadMore() {
    setLoading(true); setError('');
    try { const page = await api.audit(task.id, after); setAudit(previous => [...previous, ...page.items]); setAfter(page.next_after); }
    catch (failure) { const next = asApiError(failure); setError(next.message); onFailure(next); }
    finally { setLoading(false); }
  }
  function switchTab(next: Tab, focus = true) { if (pending) return; if (bodyRef.current) positions.current[tab] = bodyRef.current.scrollTop; groupViews.current[tabGroup(next)] = next; setTab(next); if (focus) document.getElementById(`${tabId}-tab-${tabGroup(next)}`)?.focus(); }
  function inspectRun(id: string) { setSelectedRun(id); switchTab('runs'); }
  function showRequirements() { focusRequirements.current = true; setRequirementsOpen(true); switchTab('overview', false); }

  return <aside ref={drawer.panel} id={inDialog ? `${tabId}-detail` : 'task-detail'} className="detail-panel task-inspector" aria-label="任务详情" onKeyDown={event => {
    if (
      !inDialog
      && !pending
      && event.key === 'Escape'
      && (!event.defaultPrevented || isHintDismissal(event.nativeEvent))
      && !event.nativeEvent.isComposing
      && event.keyCode !== 229
      && !isEditableTarget(event.target)
      && !(event.target as Element).closest('[role="dialog"]')
    ) {
      event.stopPropagation();
      onClose();
    }
  }}>
    <header className="detail-header">{!inDialog && <div className="detail-topline"><span className="eyebrow">任务详情</span><div className="task-detail-heading-actions">{task.available_actions.includes('revise') && <IconButton size="sm" label="修订要求" icon={<GitBranch size={16}/>} disabled={!connected} onClick={() => onAction('revise')}/>}<IconButton ref={closeRef} size="sm" label="关闭任务详情" icon={<X size={16}/>} onClick={onClose}/></div></div>}
      <h2>{task.current_revision.requirements.goal}</h2>
      <div className="detail-meta"><StatusBadge status={task.status}/>{latestStartup && <StatusChip dot tone="red">最近启动失败</StatusChip>}<span>修订 r{task.current_revision.number}</span><span>{task.coordinator_id ? `主控 ${instanceName(instances, task.coordinator_id)}` : '未指定主控'}</span></div>
      <div className="task-control-strip"><div className="task-actions" aria-label="任务控制">{inDialog && task.available_actions.includes('revise') && <Button size="sm" variant="quiet" className="px-2" icon={<GitBranch size={14}/>} disabled={!connected} onClick={() => onAction('revise')}>修订要求</Button>}{task.available_actions.filter(action => action !== 'revise').map(action => {
        const { label, icon: Icon } = ACTIONS[action];
        const quiet = action === 'pause' || action === 'cancel';
        return <Button key={action} size="sm" variant={action === 'cancel' ? 'danger-quiet' : action === 'resume' || action === 'reopen' ? 'secondary' : 'quiet'} className={quiet ? 'px-2' : undefined} icon={<Icon size={14}/>} disabled={!connected} onClick={() => onAction(action)}>{label}</Button>;
      })}</div>{execution && <div className="task-execution-strip" aria-label="当前任务下一步">{execution}</div>}</div>
    </header>
    <div className="tabs detail-tabs" role="tablist" aria-label="任务详情内容">{TABS.map(({ id, label, icon: Icon }, index) => <button key={id} id={`${tabId}-tab-${id}`} type="button" role="tab" aria-selected={group === id} aria-controls={`${tabId}-panel-${id}`} tabIndex={group === id ? 0 : -1} disabled={pending} onClick={() => switchTab(groupViews.current[id], false)} onKeyDown={event => {
      if (event.nativeEvent.isComposing) return;
      if (event.key === 'ArrowRight' || event.key === 'ArrowLeft') { event.preventDefault(); switchTab(groupViews.current[TABS[(index + (event.key === 'ArrowRight' ? 1 : TABS.length - 1)) % TABS.length].id]); }
      else if (event.key === 'Home' || event.key === 'End') { event.preventDefault(); switchTab(groupViews.current[TABS[event.key === 'Home' ? 0 : TABS.length - 1].id]); }
    }}><Icon size={15}/>{label}</button>)}</div>
    {!!views.length && <div className="task-detail-views" role="group" aria-label={group === 'submissions' ? '交付内容' : group === 'runs' ? '运行内容' : '历史记录'}>{views.map(view => <button type="button" key={view.id} aria-pressed={tab === view.id} disabled={pending} onClick={() => switchTab(view.id, false)}>{view.label}</button>)}</div>}
    <div ref={bodyRef} className="detail-body" id={`${tabId}-panel-${group}`} role="tabpanel" aria-labelledby={`${tabId}-tab-${group}`} tabIndex={0} onScroll={event => { if (visible) positions.current[tab] = event.currentTarget.scrollTop; }}>
      {tab === 'overview' && <div className="task-overview">
        <section className="task-next-step" aria-label="当前状态与下一步"><span className="eyebrow">当前工作</span><p>{GUIDANCE[task.status]}</p>{!connected && <Notice tone="warning" compact>连接已中断，暂不能提交操作。</Notice>}</section>
        {candidate && <section className="task-overview-submission" aria-label="当前待验收提交"><header><h3>当前待验收</h3><Tag>提交 r{candidate.revision}</Tag>{candidate.outcome === 'blocked' && <StatusChip dot tone="amber">受阻</StatusChip>}{candidate.outcome === 'no_change' && <Tag>无需改动</Tag>}</header><p>{candidate.summary}</p><span>{candidate.artifacts.length} 项产物引用 · {candidate.checks.length} 项报告检查</span>{!!candidate.remaining_work.length && <p className="task-overview-warning">报告的未完成项：{candidate.remaining_work.join('；')}</p>}<Button size="sm" onClick={() => switchTab('submissions')}>查看提交与验收依据 <ArrowRight size={14}/></Button></section>}
        {!candidate && currentAcceptance && <section className="task-overview-submission"><header><h3>当前验收依据</h3><StatusChip dot tone="green">r{currentAcceptance.revision}</StatusChip></header><p>{currentAcceptance.rationale}</p><Button size="sm" onClick={() => switchTab('submissions')}>查看正式提交与验收 <ArrowRight size={14}/></Button></section>}
        <section className="task-overview-run"><header><h3>最近运行</h3>{latestRun && <span>共 {task.runs.length} 次运行</span>}</header>{latestRun ? <button type="button" className="task-run-link" onClick={() => onInspectRun ? onInspectRun(latestRun.id) : inspectRun(latestRun.id)}><AgentAvatar runtime={instances.find(item => item.instance_id === latestRun.instance_id)?.runtime}/><span><strong>{instanceName(instances, latestRun.instance_id)}</strong><small data-state={latestStartup || latestRun.exit === 'failed' ? 'danger' : latestRun.withdrawal || latestRun.exit === 'interrupted' ? 'warning' : latestRun.started && !latestRun.exit ? 'running' : undefined}>派发 r{latestRun.dispatched_revision} · {latestRun.withdrawal ? '派发已撤回' : latestStartup ? startupFailureTitle(latestStartup) : latestRun.exit ? EXIT[latestRun.exit] : latestRun.started ? '已开始' : latestRun.delivered ? '已送达，开工未确认' : '送达未确认'}</small></span><ArrowRight size={16}/></button> : <p className="choice-help">尚未派发。</p>}</section>
        <details className="task-current-requirements" open={requirementsOpen}><summary ref={requirementsRef} onClick={event => { event.preventDefault(); setRequirementsOpen(value => !value); }}>完整要求 · r{task.current_revision.number}<ChevronDown size={16}/></summary><RequirementView value={task.current_revision.requirements}/><TaskSourceFacts task={task} onOpenTask={onOpenTask}/><TaskCoordinatorHistory task={task} instances={instances}/><TechnicalDetails values={{ '任务 ID': task.id, '记录版本': task.version, '项目助手 ID': task.coordinator_id }}/></details>
      </div>}
      {tab === 'revisions' && <div className="revision-list">{[...task.revisions].reverse().map(revision => <details key={revision.number} open={revision.number === task.current_revision.number} className="revision-item"><summary><span className="revision-dot"/><strong>修订 r{revision.number}</strong>{revision.number === task.current_revision.number && <Tag>当前要求</Tag>}<ChevronDown size={16}/></summary><div className="revision-content"><p className="revision-reason">{revision.reason ?? '首次记录任务要求'}</p>{revision.number === task.current_revision.number ? <Button size="sm" onClick={showRequirements}>查看当前完整要求 <ArrowRight size={14}/></Button> : <RequirementView value={revision.requirements}/>}</div></details>)}</div>}
      {tab === 'materials' && projectId && <TaskMaterialsSection api={api} projectId={projectId} taskId={task.id} task={task} runId={materialRunId} onRunChange={setMaterialRunId} connected={connected} instances={instances} onFailure={onFailure} embedded={embedded} visible={visible} onPendingChange={value => childPending('materials', value)} onOpenRun={onOpenRun ? (taskId, runId) => { if (taskId === task.id) setMaterialRunId(runId); else onOpenRun(taskId, runId); } : undefined}/>}
      {tab === 'submissions' && <><IndependentReviewPanel key={`${api.conversationId ?? 'default'}:${task.id}`} api={api} projectId={projectId ?? task.project_id} task={task} connected={connected} visible={visible} instances={instances} onFailure={onFailure} onPendingChange={value => childPending('independent-review', value)} onOpenTask={onOpenTask} onOpenRun={onOpenRun}/><SubmissionHistory task={task} instances={instances}/></>}
      {(tab === 'runs' || tab === 'changes') && (task.runs.length > 1 || selectedRun || tab === 'changes' && task.runs.length > 0) && <label className="field run-history-filter">查看运行<select value={selectedRun} disabled={pending} onChange={event => setSelectedRun(event.target.value)}><option value="">全部运行 · {task.runs.length} 次</option>{selectedRun && !task.runs.some(run => run.id === selectedRun) && <option value={selectedRun}>所选运行记录未载入</option>}{task.runs.map(run => <option key={run.id} value={run.id}>{runName(task.runs, run.id, instances)}</option>)}</select></label>}
      {tab === 'changes' && <TaskChanges api={api} projectId={projectId ?? task.project_id} taskId={task.id} runId={selectedRun || null} connected={connected} visible={visible} instances={instances} onFailure={onFailure} onOpenFile={onOpenFile} onReferenceFile={onReferenceFile} disabled={pending}/>}
      {tab === 'runs' && <>
        {selectedRun && !shownRuns.length && <Notice tone="warning">未找到来源运行，未切换到其他运行。<TechnicalDetails values={{ '运行 ID': selectedRun }}/></Notice>}
        {task.runs.length === 0 ? <EmptyState icon={<CircleDashed size={28}/>} title="还没有运行记录"/>
          : <div className="run-list">{shownRuns.map(run => {
            const startup = runStartupFailure(run);
            const chip = runChipState(run, Boolean(startup));
            const runtime = instances.find(item => item.instance_id === run.instance_id)?.runtime;
            return <article className="run-item panel" key={run.id}>
            <header className="run-item-header">
              <div className="run-item-title-row"><AgentAvatar runtime={runtime} className="run-item-avatar"/><strong>{instanceName(instances, run.instance_id)}</strong><StatusChip dot tone={chip.tone}>{chip.label}</StatusChip></div>
              <div className="run-item-meta-row"><span className="run-item-attempt tabular-nums">第 {task.runs.indexOf(run) + 1} 次 · 派发 r{run.dispatched_revision}</span>{onInspectRun && <Button size="sm" variant="quiet" className="px-2" onClick={() => onInspectRun(run.id)}>查看运行记录 <ArrowRight size={14}/></Button>}</div>
            </header>
            <StartupFailureNotice failure={startup}/><dl className="fact-list run-facts"><div><dt>输入送达</dt><dd data-state={run.delivered ? undefined : 'muted'}>{run.delivered ? '已确认' : '未确认'}</dd></div><div><dt>原生开始</dt><dd data-state={run.started ? undefined : 'muted'}>{run.started ? '已确认' : '未确认'}</dd></div><div><dt>原生退出</dt><dd data-state={run.exit === 'failed' ? 'danger' : run.exit === 'interrupted' ? 'warning' : !run.exit ? 'muted' : undefined}>{run.exit ? EXIT[run.exit] : '未确认退出'}</dd></div><div><dt>本轮审查</dt><dd data-state={run.review_closed ? 'success' : 'muted'}>{run.review_closed ? '已关闭' : '尚未关闭'}</dd></div></dl><RunRevisionFacts run={run} instances={instances} collapsed/><RunPriceFacts value={run.usage_price} instances={instances}/><RunConfiguration task={task} run={run} api={api} connected={connected} onSaved={onTaskSaved} onFailure={onFailure} onOpenTask={onOpenTask} onPendingChange={value => childPending(`budget:${run.id}`, value)}/>
          </article>;
          })}</div>}
        {(task.submissions.length > 0 || !!task.reviews?.length) && <SubmissionHistory task={task} runId={selectedRun || undefined} instances={instances}/>}
      </>}
      {tab === 'activity' && <>{!loading && !error && audit.length === 0 && <EmptyState icon={<History size={26}/>} title="暂无活动记录"/>}<ol className="audit-list">{audit.map(item => <li key={item.sequence}><span className="audit-dot"/><div><strong>{OPERATIONS[item.operation] ?? item.operation}</strong><p>顺序 {item.sequence} · 版本 {item.version}</p><TechnicalDetails values={{ '命令 ID': item.command_id }}/></div></li>)}</ol>{error && <ErrorNotice tone="error" role="alert" summary="活动记录没有载入，请稍后重试。" detail={error}/>}{loading && <InlineLoading>正在读取活动…</InlineLoading>}{after && <Button className="full-width" disabled={loading || !connected} onClick={() => void loadMore()}>加载更多活动 <ArrowRight size={14}/></Button>}</>}
    </div>
  </aside>;
}

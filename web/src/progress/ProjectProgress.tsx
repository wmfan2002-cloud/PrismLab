import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { ArrowUpRight, BookOpen, CircleHelp, ClipboardList, FileCheck2, Flag, RefreshCw } from 'lucide-react';
import { ApiClient, ApiError, asApiError, type TaskSummary } from '../api';
import { Button, EmptyState, IconButton, InlineLoading, Notice, StatusBadge, TextButton } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { taskName } from '../chat/taskPresentation';
import { approvalStatusLabel, approvalTitle, instanceName } from '../chat/labels';
import { reportedBudgetReason } from '../chat/ReportedBudget';
import { turnsExhausted } from '../chat/usage';
import { workerState } from '../chat/workerState';
import type { AgentInstance, Message, ProjectSnapshot, RecoveryItem, WorkerCard } from '../chat/types';
import { formatMaterialTime, materialRef } from '../materials/presentation';
import type { MaterialRef, MaterialView } from '../materials/types';
import { groupProjectMaterials, projectQuestions, tasksNeedingAction, unlistedCoordinatorRecovery } from './presentation';
import { useProjectIndex, type IndexState } from './useProjectIndex';
import RecordedPlanDialog from '../customization/RecordedPlanDialog';
import type { PlanView } from '../customization/types';
import { ContextSurface } from '../ui/ContextSurface';
import type { RunOutputsTarget } from '../materials/RunOutputsDialog';
import DelegationTopologyPanel, { type DelegationTopologyTask } from './DelegationTopologyPanel';
import CommsAuditFeed from './CommsAuditFeed';

type ProgressView = 'overview' | 'topology' | 'comms';

type Props = {
  api: ApiClient; project: ProjectSnapshot; instances: AgentInstance[]; workers: WorkerCard[]; connected: boolean;
  messages?: readonly Message[];
  onClose: () => void; onFailure: (error: ApiError) => void; onTask: (id?: string) => void; onRun: (taskId: string, runId: string) => void;
  onMaterial: (ref?: MaterialRef) => void; onQuestion: (id: string) => void; onApproval: (id: string) => void;
  onRecovery: (item?: RecoveryItem) => void; onHandoff: () => void; onAuthorization: () => void;
  onOutputs?: (target: RunOutputsTarget) => void;
  embedded?: boolean; active?: boolean;
};

function IndexNotice<T>({ index, label }: { index: IndexState<T>; label: string }) {
  // A background refresh of a complete index only spins the header refresh button; a status line here would make
  // every poll and window focus shift the whole panel.
  if (index.complete && !index.error) return null;
  return <div className="progress-index-state" role="status">
    {index.error ? <ErrorNotice tone="warning" compact summary={index.complete ? `${label}没有刷新，显示上次读取的内容。` : `${label}尚未完整读取，请刷新。`} detail={index.error}/>
      : index.loading ? <span>{index.complete ? `正在刷新${label}…` : `正在读取${label}… 已载入 ${index.items.length} 项`}</span>
        : !index.complete ? <span>{label}尚未完整读取。</span> : <span>{label}已完整读取 · {index.items.length} 项</span>}
  </div>;
}

function Section({ title, icon, children, action }: { title: string; icon: ReactNode; children: ReactNode; action?: ReactNode }) {
  return <section className="progress-section" aria-label={title}><header><h3>{icon}{title}</h3>{action}</header>{children}</section>;
}
function Collection<T>({ items, render, label }: { items: T[]; render: (item: T) => ReactNode; label: string }) {
  return <><div className="progress-list">{items.slice(0, 5).map(render)}</div>{items.length > 5 && <details className="progress-more"><summary>查看其余 {items.length - 5} 项{label}</summary><div className="progress-list">{items.slice(5).map(render)}</div></details>}</>;
}

/** A project reading surface. All decisions stay in their existing guarded dialog or task detail. */
export default function ProjectProgress(props: Props) {
  const { api, project, connected, onFailure, workers, instances } = props;
  const index = useProjectIndex(api, project.project_id, connected && props.active !== false, onFailure);
  const [view, setView] = useState<ProgressView>('overview');
  const [selectedPlan, setSelectedPlan] = useState<PlanView | null>(null);
  const [loadedMessages, setLoadedMessages] = useState<{ scopeKey: string; items: Message[] } | null>(null);
  const [commsLoading, setCommsLoading] = useState(false);
  const [commsError, setCommsError] = useState('');
  const [commsRefreshTick, setCommsRefreshTick] = useState(0);
  const planOpener = useRef<HTMLButtonElement | null>(null);
  const commsScopeKey = JSON.stringify([project.project_id, project.conversation_id ?? 'default']);

  useEffect(() => {
    setLoadedMessages(null);
    setCommsError('');
    setCommsLoading(false);
  }, [commsScopeKey, api]);

  useEffect(() => {
    if (view !== 'comms' || props.messages !== undefined || !connected || props.active === false) {
      setCommsLoading(false);
      return;
    }
    if (typeof api.messages !== 'function') return;
    let current = true;
    setCommsLoading(true);
    setCommsError('');

    void (async () => {
      const all: Message[] = [];
      const seenIds = new Set<string>();
      const cursors = new Set<string>();
      let after: string | null = null;
      try {
        do {
          const page = await api.messages(project.project_id, after);
          if (!current) return;
          for (const msg of page.items) {
            if (!seenIds.has(msg.id)) {
              seenIds.add(msg.id);
              all.push(msg);
            }
          }
          after = page.next_after;
          if (after !== null && cursors.has(after)) {
            throw new ApiError('invalid_cursor', '通讯分页游标未推进，请重试。', 422);
          }
          if (after !== null) cursors.add(after);
        } while (after !== null);
        if (current) setLoadedMessages({ scopeKey: commsScopeKey, items: all });
      } catch (failure) {
        if (current) {
          const next = asApiError(failure);
          setCommsError(next.message);
          onFailure(next);
        }
      } finally {
        if (current) setCommsLoading(false);
      }
    })();

    return () => {
      current = false;
    };
  }, [view, props.messages, props.active, connected, api, project.project_id, commsScopeKey, commsRefreshTick, onFailure]);

  const commsMessages: readonly Message[] = props.messages
    ?? (loadedMessages?.scopeKey === commsScopeKey ? loadedMessages.items : []);

  const topologyTasks = useMemo<DelegationTopologyTask[]>(() => {
    const workerIds = new Set(workers.map(item => item.task_id));
    const fallbackTasks: DelegationTopologyTask[] = index.tasks.items
      .filter(item => !workerIds.has(item.id))
      .map(item => ({
        task_id: item.id,
        run_id: null,
        instance_id: null,
        label: '未分配执行者',
        goal: item.current_revision.requirements.goal,
        revision: item.current_revision.number,
        status: item.status,
        delivered: false,
        started: false,
        exit: null,
        submitted: item.submission_count > 0,
        summary: null,
        artifacts: [],
        checks: [],
        pending_question: null,
        current_revision: item.current_revision.number,
        current_goal: item.current_revision.requirements.goal,
        task_version: item.version,
        control: item.control,
        submission_id: null,
        submission_revision: null,
        remaining_work: [],
        coordinator_id: item.coordinator_id,
      }));
    return [...workers, ...fallbackTasks];
  }, [workers, index.tasks.items]);

  const taskTitles = useMemo<Record<string, string>>(() => {
    const titles: Record<string, string> = {};
    for (const item of index.tasks.items) {
      const goal = item.current_revision.requirements.goal;
      if (goal) titles[item.id] = goal;
    }
    return titles;
  }, [index.tasks.items]);

  const { goals, evidence } = groupProjectMaterials(index.materials.items);
  const { unanswered, delivery } = projectQuestions(project);
  const taskActions = tasksNeedingAction(index.tasks.items).filter(task => task.status !== 'awaiting_authorization' || !project.pending_approvals.some(approval => approval.task_id === task.id && approval.kind === 'dispatch'));
  const waitingDispatch = taskActions.filter(task => task.status === 'awaiting_authorization');
  const budgetReason = reportedBudgetReason(project.reported_budget);
  const needsAuthorization = !project.authorization.native_config || !project.authorization.model_calls || turnsExhausted(project.authorization);
  const noSnapshotActions = !unanswered.length && !delivery.length && !project.pending_approvals.length && !project.recovery_items.length && !project.recovery && !project.handoff_pending && !budgetReason && !needsAuthorization;
  const navigate = (action: () => void) => { if (!props.embedded) props.onClose(); action(); };
  function closePlan() {
    setSelectedPlan(null);
    window.requestAnimationFrame(() => { if (planOpener.current?.isConnected && !planOpener.current.closest('[hidden], [inert]')) planOpener.current.focus({ preventScroll: true }); });
  }
  function plan(item: PlanView) {
    const pending = project.pending_approvals.some(approval => approval.kind === 'plan' && approval.proposed_plan?.plan_id === item.plan_id);
    return <article className="progress-record progress-plan" key={item.plan_id}><button className="progress-record-open" aria-label={`查看计划：${item.definition.name}`} onClick={event => { planOpener.current = event.currentTarget; setSelectedPlan(item); }}><span className="progress-record-meta">{pending ? '待确认' : item.state === 'materialized' ? '已生成任务' : '草稿'} · v{item.version} · {item.definition.steps.length} 项任务</span><strong>{item.definition.name}</strong></button></article>;
  }
  function material(item: MaterialView) {
    return <article className="progress-record" key={item.material_id}>
      <button className="progress-record-open" onClick={() => navigate(() => props.onMaterial(materialRef(item)))}><span className="progress-record-meta">{item.category || '未分类'} · v{item.version}</span><strong>{item.title}</strong><span className="progress-record-meta">{formatMaterialTime(item.created_at_ms)}</span></button>
      {item.origin && <TextButton onClick={() => navigate(() => item.origin!.run_id ? props.onRun(item.origin!.task_id, item.origin!.run_id) : props.onTask(item.origin!.task_id))}>来源{item.origin.run_id ? '运行' : '任务'} · r{item.origin.revision}<ArrowUpRight size={14}/></TextButton>}
    </article>;
  }
  function task(item: TaskSummary) {
    const worker = workers.find(value => value.task_id === item.id);
    const state = worker && workerState(worker);
    return <article className="progress-record" key={item.id}>
      <button className="progress-record-open" onClick={() => navigate(() => props.onTask(item.id))}><span className="progress-record-top"><StatusBadge status={item.status}/><span className="progress-record-meta">当前要求 r{item.current_revision.number}</span></span><strong>{taskName(item)}</strong>{index.tasks.items.filter(task => task.current_revision.requirements.goal === item.current_revision.requirements.goal).length > 1 && <span className="progress-record-meta">{item.current_revision.requirements.work_scope}</span>}</button>
      {worker?.run_id && state && <div className="progress-run"><span>{instanceName(instances, worker.instance_id, '未指定实例')} · 运行 r{worker.revision}{worker.submitted ? ` · 提交 r${worker.submission_revision ?? worker.revision}` : ''}</span><span>{state.label}{worker.exit ? ` · 原生${worker.exit === 'failed' ? '失败退出' : worker.exit === 'interrupted' ? '中断' : '正常退出'}` : ''}</span><TextButton onClick={() => navigate(() => props.onRun(item.id, worker.run_id!))}>查看这次运行<ArrowUpRight size={14}/></TextButton></div>}
    </article>;
  }
  const action = (key: string, label: string, text: string, open: () => void, disabled = false) => <button key={key} className="progress-action" disabled={disabled} onClick={() => navigate(open)}><span>{label}</span><strong>{text}</strong><ArrowUpRight size={14}/></button>;
  const refreshing = index.tasks.loading || index.materials.loading || index.plans.loading || commsLoading;
  const refresh = <IconButton size="sm" label="刷新进展" icon={<RefreshCw size={16}/>} busy={refreshing} disabled={!connected || refreshing} onClick={() => { void index.refresh(); if (view === 'comms' && props.messages === undefined) setCommsRefreshTick(tick => tick + 1); }}/>;
  const arrangeTask = <Button size="sm" onClick={() => navigate(() => props.onTask())}>安排任务</Button>;
  const noPlansOrGoals = !index.plans.items.length && index.plans.complete && !index.plans.error && !goals.length && index.materials.complete;
  return <><ContextSurface embedded={props.embedded} title={project.conversation_id ? '对话进展' : '项目进展'} wide className="progress-modal" onClose={props.onClose} active={props.active !== false && !selectedPlan}
    actions={props.embedded ? undefined : refresh}>
    {!props.embedded && <div className="progress-heading"><h2>{project.conversation_name ?? project.name}</h2></div>}
    <div className="progress-body">
      <div className="progress-view-bar">
        <div className="delegation-view-switch" role="group" aria-label="进展视图切换">
          <button
            type="button"
            className="delegation-view-btn"
            aria-pressed={view === 'overview'}
            onClick={() => setView('overview')}
          >
            进展概览
          </button>
          <button
            type="button"
            className="delegation-view-btn"
            aria-pressed={view === 'topology'}
            onClick={() => setView('topology')}
          >
            委派拓扑
          </button>
          <button
            type="button"
            className="delegation-view-btn"
            aria-pressed={view === 'comms'}
            onClick={() => setView('comms')}
          >
            通讯审计
          </button>
        </div>
        {props.embedded && refresh}
      </div>
      {!connected && <Notice tone="warning">连接中断，已载入内容保留；项目进展尚未刷新。</Notice>}
      {project.status === 'paused' && <Notice tone="info" compact>{project.conversation_id ? '此对话已暂停。' : '项目已暂停。'}查看进展不会恢复执行或唤醒 Agent。</Notice>}
      {view === 'overview' && <div className="progress-grid">
        <Section title="目标与计划" icon={<Flag size={16}/>} action={<TextButton onClick={() => navigate(() => props.onMaterial())}>资料库<ArrowUpRight size={14}/></TextButton>}>
          <IndexNotice index={index.plans} label="工作计划"/>
          <Collection items={index.plans.items} render={plan} label="工作计划"/>
          {noPlansOrGoals
            ? <EmptyState compact title="还没有工作计划" action={<Button size="sm" onClick={() => navigate(() => props.onMaterial())}>记录目标或决定</Button>}/>
            : !index.plans.items.length && index.plans.complete && !index.plans.error && <p className="progress-hint">还没有已记录的工作计划。</p>}
          {goals.length > 0 && <h4 className="progress-material-heading">目标与决定资料</h4>}
          <IndexNotice index={index.materials} label="资料索引"/>
          <Collection items={goals} render={material} label="目标与计划"/>
          {!goals.length && index.materials.complete && !noPlansOrGoals && <TextButton onClick={() => navigate(() => props.onMaterial())}>记录目标或决定<ArrowUpRight size={14}/></TextButton>}
        </Section>
        <Section title="需要处理" icon={<CircleHelp size={16}/>}>
          <div className="progress-list">
            {unanswered.map(item => action(`question-${item.id}`, '待答问题', item.question, () => props.onQuestion(item.id)))}
            {delivery.map(item => action(`delivery-${item.id}`, '答复投递待处理', item.question, () => props.onQuestion(item.id)))}
            {project.pending_approvals.map(item => action(`approval-${item.id}`, approvalStatusLabel(item), approvalTitle(item, index.tasks.items.find(task => task.id === item.task_id)?.current_revision.requirements.goal ?? workers.find(worker => worker.task_id === item.task_id)?.current_goal), () => props.onApproval(item.id), !connected))}
            {project.recovery_items.map(item => <button key={`recovery-${item.session_id}`} className="progress-action" onClick={() => navigate(() => props.onRecovery(item))}>
              <span>{item.role === 'coordinator' ? '主控原生会话待核对' : '执行者运行待核对'}</span><strong>{instanceName(instances, item.instance_id)}</strong><span>{item.reason}</span>
              <span className="progress-recovery-detail">{item.task_id && <span>{taskName(index.tasks.items.find(task => task.id === item.task_id) ?? workers.find(worker => worker.task_id === item.task_id), item.revision)}</span>}{item.run_id && <span>待核对的运行{item.revision !== null ? ` · 要求 r${item.revision}` : ''}</span>}</span><ArrowUpRight size={14}/>
            </button>)}
            {unlistedCoordinatorRecovery(project) && action('recovery', '主控原生会话待恢复', project.recovery!.reason, () => props.onRecovery())}
            {project.handoff_pending && action('handoff', '主控交接待恢复', '继续原已确认交接', props.onHandoff, !project.handoff_recovery)}
            {(budgetReason || needsAuthorization) && action('authorization', '用量设置', budgetReason ?? 'Agent 使用已关闭或已达到轮次上限', props.onAuthorization)}
            {taskActions.filter(item => item.status !== 'awaiting_authorization').map(item => action(`task-${item.id}`, item.status === 'awaiting_review' ? '待验收' : '任务待核对', item.current_revision.requirements.goal, () => props.onTask(item.id)))}
          </div>
          {waitingDispatch.length > 0 && <details className="progress-more"><summary>待安排的任务 · {waitingDispatch.length}</summary><div className="progress-list">{waitingDispatch.map(item => action(`task-${item.id}`, '查看待派发任务', item.current_revision.requirements.goal, () => props.onTask(item.id)))}</div></details>}
          {noSnapshotActions && !taskActions.length && index.tasks.complete && !index.tasks.error && <p className="progress-hint">暂无需要你处理的事项。</p>}
        </Section>
        <Section title="当前工作" icon={<ClipboardList size={16}/>} action={<TextButton onClick={() => navigate(() => props.onTask())}>任务管理<ArrowUpRight size={14}/></TextButton>}>
          <IndexNotice index={index.tasks} label="任务索引"/>
          <Collection items={index.tasks.items} render={task} label="任务"/>
          {!index.tasks.items.length && index.tasks.complete && <EmptyState compact title="还没有任务" action={arrangeTask}/>}
        </Section>
        <Section title="结果与证据" icon={<FileCheck2 size={16}/>} action={<TextButton onClick={() => navigate(() => props.onMaterial())}><BookOpen size={14}/>全部资料</TextButton>}>
          {evidence.length > 0 && <p className="progress-hint">按登记时间排列。</p>}
          <Collection items={evidence} render={material} label="资料"/>
          {!evidence.length && index.materials.complete && <EmptyState compact title="还没有结果或证据" action={<Button size="sm" onClick={() => navigate(() => props.onMaterial())}>登记资料</Button>}/>}
          {!index.materials.complete && <p className="progress-hint">资料索引尚未完整读取。</p>}
        </Section>
      </div>}
      {view === 'topology' && (
        <section className="progress-view" aria-label="委派拓扑">
          <DelegationTopologyPanel
            tasks={topologyTasks}
            instances={instances}
            coordinatorId={project.coordinator?.instance_id ?? null}
            pendingApprovals={project.pending_approvals}
            pendingQuestions={project.pending_questions}
            writeScopeWarnings={project.write_scope_warnings}
            projectRecovery={project.recovery}
            emptyAction={arrangeTask}
            onOpenWorker={id => navigate(() => props.onTask(id))}
            onOpenApproval={id => navigate(() => props.onApproval(id))}
            onOpenQuestion={id => navigate(() => props.onQuestion(id))}
          />
        </section>
      )}
      {view === 'comms' && (
        <section className="progress-view" aria-label="通讯审计">
          {commsError && props.messages === undefined && (
            <ErrorNotice tone="warning" compact summary="通讯记录读取失败，请刷新重试。" detail={commsError}/>
          )}
          {commsLoading && commsMessages.length === 0 && props.messages === undefined ? (
            <InlineLoading>正在读取跨 Agent 通讯审计流…</InlineLoading>
          ) : (
            <CommsAuditFeed
              messages={commsMessages}
              instances={instances}
              coordinatorId={project.coordinator?.instance_id ?? null}
              tasks={workers}
              taskTitles={taskTitles}
              questionHistory={project.question_history}
              emptyAction={arrangeTask}
              onOpenTask={(taskId, runId) => navigate(() => (runId ? props.onRun(taskId, runId) : props.onTask(taskId)))}
            />
          )}
        </section>
      )}
    </div>
  </ContextSurface>{selectedPlan && <RecordedPlanDialog embedded={props.embedded} active={props.active} key={JSON.stringify([project.project_id, project.conversation_id, selectedPlan.plan_id])} api={api} projectId={project.project_id} plan={selectedPlan} current={index.plans.items.find(item => item.plan_id === selectedPlan.plan_id)} instances={instances} approvals={project.pending_approvals} connected={connected} returnLabel="返回进展" onClose={closePlan} onTask={id => navigate(() => props.onTask(id))} onOutputs={props.onOutputs} onApproval={approval => navigate(() => props.onApproval(approval.id))} onFailure={onFailure}/>}</>;
}

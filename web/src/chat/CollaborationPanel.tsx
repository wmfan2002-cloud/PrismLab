import { useEffect, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { ArrowUpRight, ChevronRight, ClipboardList, Search, X } from 'lucide-react';
import AgentAvatar from './AgentAvatar';
import { Button, EmptyState, IconButton, TextButton } from '../ui';
import CollaborationCard from './CollaborationCard';
import CoordinatorBadge from './CoordinatorBadge';
import { ProjectHandoffHistory } from './CoordinatorHistory';
import { AVAILABILITY, distinctRuntimeLabel, instanceRuntimeLabel } from './labels';
import { activityLine } from './transcript/presentation';
import type { FeedState } from './feed/feedStore';
import RuntimeActivityNotice from './RuntimeActivityNotice';
import { ReportedBudgetSummary } from './ReportedBudget';
import { turnUsage } from './usage';
import { canObserveWorker } from './runtimeActivity';
import { projectQuestions } from '../progress/presentation';
import PendingAttention from './PendingAttention';
import type { AgentInstance, Approval, ProjectSnapshot, RecoveryItem, WorkerCard } from './types';
import { collaborationTasks, visibleCollaborationTasks, type CollaborationFilter } from './collaborationTasks';
import ConversationPlans, { type ConversationPlansProps } from '../customization/ConversationPlans';
import { conversationPlanScope, planTaskIndex, type ConversationPlanIndex } from './collaborationPlans';

export type { CollaborationFilter } from './collaborationTasks';
export type CollaborationPlanContext = Pick<ConversationPlansProps, 'api' | 'projectId' | 'active' | 'selectedPlanId' | 'onSelectPlan' | 'onTask' | 'onFailure'>;

/**
 * Right-hand collaboration panel: the complete plan and progress first, then questions, approvals and recovery,
 * one card per task/run, and the project's authority. Every
 * control only opens the existing dialog or page; nothing here decides on its own.
 */
export default function CollaborationPanel({ project, instances, workers, runs, initializing, connected, activityConnected = false, locked, controlLocked, attentionRequest, currentWorkRequest = 0, onOpenQuestion, onOpenApproval, onOpenRecovery, onOpenCoordinatorRecovery, onOpenHandoffRecovery, onOpenWorker, onOpenOutputs, onTaskManagement, onSetup, onAuthorization, onStopProject, showRoster = true, showStop = true, embedded = false, plans, planContext, selectedFilter, onFilter }: {
  project: ProjectSnapshot; instances: AgentInstance[]; workers: WorkerCard[]; runs: FeedState['runs']; initializing: boolean;
  connected: boolean; activityConnected?: boolean; locked: boolean; controlLocked: boolean;
  onOpenQuestion: (id: string) => void; onOpenApproval: (item: Approval) => void; onOpenRecovery: (item: RecoveryItem) => void; onOpenHandoffRecovery: () => void; onOpenCoordinatorRecovery: () => void;
  onOpenWorker: (card: WorkerCard) => void; onTaskManagement: () => void; onSetup: () => void; onAuthorization: () => void; onStopProject: () => void;
  onOpenOutputs?: (taskId: string, runId: string) => void;
  selectedFilter?: CollaborationFilter; onFilter?: (value: CollaborationFilter) => void;
  showRoster?: boolean; showStop?: boolean; embedded?: boolean; attentionRequest?: number; currentWorkRequest?: number; plans?: ReactNode; planContext?: CollaborationPlanContext;
}) {
  const [localFilter, setLocalFilter] = useState<CollaborationFilter>('current'); const filter = selectedFilter ?? localFilter;
  const [query, setQuery] = useState(''); const search = useRef<HTMLInputElement>(null);
  const toolsRoot = useRef<HTMLElement>(null); const searchTrigger = useRef<HTMLButtonElement>(null);
  const [headerSlot, setHeaderSlot] = useState<HTMLElement | null>(null); const [searchOpen, setSearchOpen] = useState(false);
  useEffect(() => { if (embedded) setHeaderSlot(toolsRoot.current?.closest('.collaboration-sidebar')?.querySelector<HTMLElement>('[data-collaboration-tools]') ?? null); }, [embedded]);
  useEffect(() => { if (searchOpen) search.current?.focus(); }, [searchOpen]);
  const lastWorkRequest = useRef(currentWorkRequest);
  useEffect(() => { if (lastWorkRequest.current !== currentWorkRequest) { lastWorkRequest.current = currentWorkRequest; setQuery(''); setLocalFilter('current'); } }, [currentWorkRequest]);
  const [planDirectory, setPlanDirectory] = useState<ConversationPlanIndex | null>(null);
  const [localPlan, setLocalPlan] = useState<{ scope: string; id: string } | null>(null);
  const [expandedPeeks, setExpandedPeeks] = useState<Record<string, boolean>>({});
  function togglePeek(taskId: string) { setExpandedPeeks(previous => ({ ...previous, [taskId]: !previous[taskId] })); }
  function setFilter(value: CollaborationFilter) { setLocalFilter(value); onFilter?.(value); }
  const planScope = planContext ? conversationPlanScope(planContext.projectId, planContext.api.conversationId) : null;
  const knownPlans = planDirectory && planDirectory.scope === planScope ? planDirectory.items : null;
  const planTasks = planTaskIndex(knownPlans);
  const browsing = filter !== 'current' || !!query.trim();
  const hasPlans = !!knownPlans?.length;
  function showFullPlan(id?: string) {
    if (id && planContext && planScope) { setLocalPlan({ scope: planScope, id }); planContext.onSelectPlan?.(id); }
    setQuery(''); setFilter('current');
  }
  const { delivery } = projectQuestions(project);
  const tasks = collaborationTasks(project, workers, runs, instances).map(item => ({ ...item, search: `${item.search} ${planTasks.get(item.worker.task_id)?.plan.definition.name.toLocaleLowerCase() ?? ''}` }));
  const filtered = visibleCollaborationTasks(tasks, filter, query).filter(item => browsing || !planTasks.get(item.worker.task_id)?.displayed);
  const words = query.trim().toLocaleLowerCase().split(/\s+/).filter(Boolean);
  const matchingPlans = words.length ? (knownPlans ?? []).filter(plan => {
    const text = [plan.definition.name, plan.definition.description, ...plan.definition.steps.map(step => step.title)].join(' ').toLocaleLowerCase();
    return words.every(word => text.includes(word));
  }) : [];
  const answered = project.question_history.filter(item => (item.answer !== null || item.closed_reason) && !delivery.some(pending => pending.id === item.id));
  const stoppable = project.available_actions.includes('stop') || project.stoppable_scopes.length > 0;
  const coordinatorInstance = project.coordinator ? instances.find(item => item.instance_id === project.coordinator?.instance_id) : undefined;
  const currentCount = tasks.filter(item => item.current).length;
  const attentionCount = tasks.filter(item => item.attention).length;
  const runningCount = tasks.filter(item => item.running).length;
  const completedCount = workers.filter(item => item.status === 'completed').length;
  // Proportional SVG ribbon buckets (mutually exclusive, summing cleanly to tasks.length).
  const isFailedTask = (item: typeof tasks[number]) => item.worker.exit === 'failed' || item.worker.turn_state === 'failed' || item.worker.stage?.stage === 'failed';
  const failedBucket = tasks.filter(isFailedTask).length;
  const attentionBucket = tasks.filter(item => !isFailedTask(item) && item.attention).length;
  const runningBucket = tasks.filter(item => !isFailedTask(item) && !item.attention && item.running).length;
  const completedBucket = tasks.filter(item => !isFailedTask(item) && !item.attention && !item.running && item.worker.status === 'completed').length;
  const queuedBucket = Math.max(0, tasks.length - failedBucket - attentionBucket - runningBucket - completedBucket);
  const candidateSegments: { key: string; count: number; label: string; toneClass: string; target: CollaborationFilter }[] = [
    { key: 'attention', count: attentionBucket, label: `${attentionBucket} 项需关注`, toneClass: 'is-attention', target: 'attention' },
    { key: 'failed', count: failedBucket, label: `${failedBucket} 项失败或待核对`, toneClass: 'is-failed', target: attentionCount > 0 ? 'attention' : 'all' },
    { key: 'running', count: runningBucket, label: `${runningBucket} 项运行中`, toneClass: 'is-running', target: 'current' },
    { key: 'queued', count: queuedBucket, label: `${queuedBucket} 项排队或待开始`, toneClass: 'is-queued', target: 'current' },
    { key: 'completed', count: completedBucket, label: `${completedBucket} 项已完成`, toneClass: 'is-completed', target: 'completed' },
  ];
  const rawSegments = candidateSegments.filter(segment => segment.count > 0);
  const ribbonGap = rawSegments.length > 1 ? 1.2 : 0;
  const usableWidth = Math.max(0, 100 - ribbonGap * (rawSegments.length - 1));
  const rawTotal = rawSegments.reduce((sum, segment) => sum + segment.count, 0) || 1;
  const minSegmentWidth = rawSegments.length > 0 ? Math.min(4.5, usableWidth / rawSegments.length) : 0;
  const initialWidths = rawSegments.map(segment => Math.max(minSegmentWidth, (segment.count / rawTotal) * usableWidth));
  const widthScale = usableWidth / (initialWidths.reduce((sum, width) => sum + width, 0) || 1);
  let ribbonCursor = 0;
  const ribbonSegments = rawSegments.map((segment, index) => {
    const width = Number((initialWidths[index] * widthScale).toFixed(2));
    const x = Number(ribbonCursor.toFixed(2));
    ribbonCursor += width + ribbonGap;
    return { ...segment, x, width };
  });
  // Unlimited and unused is the default and takes no space; the line appears once there is a limit, use, or a switch turned off.
  // Zero counts print nothing; the space keeps the accessible name "全部 5".
  const count = (value: number) => value > 0 ? <>{' '}<span>{value}</span></> : null;
  const hasAuthorization = !project.authorization.native_config || !project.authorization.model_calls || project.authorization.max_turns > 0 || project.authorization.used_turns > 0;
  function closeSearch() { setSearchOpen(false); setQuery(''); window.requestAnimationFrame(() => searchTrigger.current?.focus()); }
  const headerActions = <div className="collaboration-header-actions" data-task-search-open={searchOpen || undefined}>
    {searchOpen && <label className="collaboration-header-search"><Search size={14} strokeWidth={1.75} aria-hidden/><input ref={search} type="search" aria-label="搜索任务" placeholder="任务、计划或助手" value={query} onChange={event => setQuery(event.target.value)} onKeyDown={event => { if (!event.nativeEvent.isComposing && event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); closeSearch(); } }}/><IconButton size="xs" label="关闭任务搜索" icon={<X size={14}/>} onClick={closeSearch}/></label>}
    {!searchOpen && <IconButton ref={searchTrigger} size="sm" label="搜索任务与计划" icon={<Search size={16}/>} onClick={() => setSearchOpen(true)} disabled={locked || initializing}/>}
    <IconButton size="sm" label="任务管理" icon={<ArrowUpRight size={14} strokeWidth={1.75}/>} onClick={onTaskManagement} disabled={locked}/>
  </div>;
  return <>
    {(project.coordinator || workers.length > 0) && <section className="collab-pulse-header" aria-label="团队状态" data-running={runningCount > 0 || undefined} data-attention={attentionCount > 0 || undefined}>
      <div className="collab-pulse-coordinator">
        <AgentAvatar runtime={coordinatorInstance?.runtime} className="collab-pulse-avatar"/>
        <div className="collab-pulse-identity">
          <div className="collab-pulse-title-row">
            <strong title={coordinatorInstance?.label ?? '主控'}>{coordinatorInstance?.label ?? (project.coordinator ? '主控' : '未选主控')}</strong>
            {project.coordinator && (
              <CoordinatorBadge
                label={coordinatorInstance?.label}
                runtimeLabel={coordinatorInstance ? instanceRuntimeLabel(coordinatorInstance) : null}
                size="sm"
                focusable
              />
            )}
            {runningCount > 0 && <span className="collab-running-pill"><span className="pulse-live-dot" aria-hidden="true"/>{runningCount} 运行中</span>}
          </div>
          <span className="collab-pulse-meta">
            {attentionCount > 0 ? <><span className="pulse-warn-dot" aria-hidden="true"/>{attentionCount} 项需关注{runningCount > 0 ? ` · 共 ${workers.length} 项` : ''}</>
              : workers.length > 0 ? `${completedCount} / ${workers.length} 项已完成`
              : coordinatorInstance ? instanceRuntimeLabel(coordinatorInstance) : '等待任务分工'}
          </span>
        </div>
      </div>
      {ribbonSegments.length > 0 && <div className="pulse-ribbon-wrap">
        <svg viewBox="0 0 100 6" className="pulse-ribbon" preserveAspectRatio="none" role="group" aria-label={`任务分布：运行中 ${runningCount}，需关注 ${attentionCount}，已完成 ${completedCount}，共 ${workers.length} 项`}>
          {ribbonSegments.map(segment => (
            <rect key={segment.key} x={segment.x} y={0} width={segment.width} height={6} rx={2} className={`pulse-ribbon-seg ${segment.toneClass}${filter === segment.target && browsing ? ' is-selected' : ''}`} role="button" tabIndex={0} aria-label={segment.label}
              onClick={() => setFilter(segment.target)}
              onKeyDown={event => { if (event.key === 'Enter' || event.key === ' ') { event.preventDefault(); setFilter(segment.target); } }}>
              <title>{segment.label}</title>
            </rect>
          ))}
        </svg>
      </div>}
    </section>}
    <section ref={toolsRoot} className="collab-section collaboration-work-tools" aria-label="查找任务">
      {headerSlot && createPortal(headerActions, headerSlot)}
      {workers.length > 0 || hasPlans ? <>
        {!headerSlot && <div className="collaboration-work-row"><label className="collaboration-task-search"><Search size={14} strokeWidth={1.75} aria-hidden/><input ref={search} type="search" aria-label="搜索任务" placeholder="搜索任务、计划或助手" value={query} onChange={event => setQuery(event.target.value)}/>{query && <IconButton size="sm" label="清空搜索" icon={<X size={14} strokeWidth={1.75}/>} onClick={() => { setQuery(''); search.current?.focus(); }}/>}</label>
          <IconButton size="sm" label="任务管理" icon={<ArrowUpRight size={14} strokeWidth={1.75}/>} onClick={onTaskManagement} disabled={locked}/></div>}
        <div className="collaboration-filters" role="group" aria-label="筛选任务"><button type="button" aria-pressed={filter === 'current'} onClick={() => setFilter('current')}>当前{count(currentCount)}</button><button type="button" aria-pressed={filter === 'all'} onClick={() => setFilter('all')}>全部{count(workers.length)}</button><button type="button" className={attentionCount > 0 ? 'has-attention' : undefined} aria-pressed={filter === 'attention'} onClick={() => setFilter('attention')}>需关注{count(attentionCount)}</button><button type="button" aria-pressed={filter === 'completed'} onClick={() => setFilter('completed')}>已完成{count(completedCount)}</button></div>
      </> : !headerSlot && <div className="collab-section-title"><span/><TextButton onClick={onTaskManagement} disabled={locked}><ClipboardList size={14}/>任务管理</TextButton></div>}
    </section>
    {planContext ? <ConversationPlans {...planContext} instances={instances} workers={workers} approvals={project.pending_approvals} connected={connected} locked={locked || controlLocked} onApproval={onOpenApproval}
      selectedPlanId={planContext.onSelectPlan ? planContext.selectedPlanId : localPlan && localPlan.scope === planScope ? localPlan.id : planContext.selectedPlanId}
      onSelectPlan={id => { if (planScope) setLocalPlan({ scope: planScope, id }); planContext.onSelectPlan?.(id); }} onIndex={setPlanDirectory}
      condensed={browsing} onShowFullPlan={() => showFullPlan()} taskFacts={tasks} project={project} activityConnected={activityConnected} onOpenWorker={onOpenWorker} onOpenOutputs={onOpenOutputs}/>
      : plans}
    <PendingAttention project={project} instances={instances} workers={workers} request={attentionRequest} disabled={!connected || locked || controlLocked} onQuestion={onOpenQuestion} onApproval={onOpenApproval} onRecovery={onOpenRecovery} onCoordinatorRecovery={onOpenCoordinatorRecovery} onHandoff={onOpenHandoffRecovery}/>

    {(!hasPlans || browsing || filtered.length > 0) && <section className="collab-section" aria-label="任务与运行">
      {(!embedded || workers.length > 0 && (browsing || hasPlans)) && <div className="collab-section-title"><h3>{browsing ? query.trim() ? '搜索结果' : '任务与运行' : hasPlans ? '计划外工作' : '任务与运行'}</h3>{browsing && <TextButton disabled={locked} onClick={() => showFullPlan()}>返回当前工作</TextButton>}</div>}
      {!!query.trim() && <p className="collaboration-task-result" role="status">匹配 {filtered.length} 项任务{matchingPlans.length > 0 && ` · ${matchingPlans.length} 个计划`}</p>}
      {matchingPlans.length > 0 && <div className="collaboration-plan-matches" aria-label="匹配的工作计划">{matchingPlans.map(plan => <button type="button" key={plan.plan_id} disabled={locked || controlLocked} onClick={() => showFullPlan(plan.plan_id)}><span><strong>{plan.definition.name}</strong><small>{plan.state === 'draft' ? '计划草稿' : '工作计划'} · {plan.definition.steps.length} 项步骤</small></span><ChevronRight size={14}/></button>)}</div>}
      {filtered.length > 0 && <div className="collaboration-worker-tree" data-has-coordinator={!!project.coordinator || undefined}>
        {filtered.map(taskItem => {
          const { worker: item, state, instance, historical, run, compact, resultLabel, resultCurrent, running } = taskItem;
          const cardTone = isFailedTask(taskItem) ? 'red' as const : state.tone;
          const source = planTasks.get(item.task_id)?.plan;
          const summaryText = historical ? `要求已更新${item.submitted ? '，旧要求的结果已保留' : '，最近运行对应旧要求'}。` : resultCurrent && item.summary?.trim() ? item.summary : state.detail ?? item.pending_question ?? (resultLabel && resultLabel !== state.label ? resultLabel : item.summary) ?? undefined;
          const liveActivityText = run?.latest_activity ? activityLine(run.latest_activity, run.turn_state, instances, workers) : undefined;
          const peekOutput = run?.latest_activity?.output_preview?.text?.trim() || undefined;
          const peekFiles = run?.latest_activity?.files?.map(file => file.path).filter((path): path is string => !!path);
          return <div key={item.task_id} className="collaboration-worker-node" data-running={running || undefined} data-tone={cardTone}>
            <CollaborationCard title={item.current_goal} instanceLabel={instance?.label ?? item.label} runtime={instance?.runtime} runtimeLabel={instance ? distinctRuntimeLabel(instance) : undefined} stateLabel={state.label} tone={cardTone} compact={compact} revision={item.current_revision} disabled={locked || controlLocked}
              sourceLabel={source ? source.definition.name : undefined} onSource={source ? () => showFullPlan(source.plan_id) : undefined}
              onOpenOutputs={item.run_id && onOpenOutputs ? () => onOpenOutputs(item.task_id, item.run_id!) : undefined}
              summary={summaryText}
              activityNotice={<RuntimeActivityNotice state={run?.turn_state} lastActivityAt={run?.last_activity_at_ms} enabled={activityConnected && canObserveWorker(project, item)}/>}
              activity={running ? liveActivityText : undefined} activityLive={running}
              peekExpanded={!!expandedPeeks[item.task_id]} onTogglePeek={() => togglePeek(item.task_id)}
              peekSummary={summaryText} peekActivity={liveActivityText} peekOutput={peekOutput} peekFiles={peekFiles}
              artifacts={item.artifacts.length} materials={item.material_count} resourceRouting={item.resource_routing} open={false} onOpen={() => onOpenWorker(item)}/>
          </div>;
        })}
      </div>}
      {(workers.length > 0 || hasPlans) && !filtered.length && !matchingPlans.length && <div className="collaboration-filter-empty"><p>{query.trim() ? '当前筛选中没有匹配的任务或计划。' : filter === 'current' ? '当前没有未完成或待处理的任务。' : filter === 'attention' ? '没有需要关注的任务' : '还没有已完成的任务'}</p>{query && <TextButton onClick={() => { setQuery(''); search.current?.focus(); }}>清空搜索</TextButton>}{filter !== 'all' && <TextButton onClick={() => setFilter('all')}>查看全部任务</TextButton>}</div>}
      {workers.length === 0 && !initializing && !hasPlans && <EmptyState compact icon={<ClipboardList size={26}/>} title="还没有任务"/>}
    </section>}

    {(answered.length > 0 || !!project.handoffs?.length) && <section className="collab-section" aria-label="记录">
      {answered.length > 0 && <details className="question-history"><summary>已回答问题与记录</summary>{answered.map(item => <TextButton key={item.id} onClick={() => onOpenQuestion(item.id)} disabled={locked || controlLocked}>{item.question}</TextButton>)}</details>}
      <ProjectHandoffHistory handoffs={project.handoffs} instances={instances}/>
    </section>}

    {!initializing && showRoster && <section className="collab-section selected-executors" aria-label="执行者">
      <div className="collab-section-title"><h3>执行者</h3></div>
      {project.executor_ids.length ? project.executor_ids.map(id => { const instance = instances.find(item => item.instance_id === id); return <div key={id}><AgentAvatar runtime={instance?.runtime}/><span><strong title={instance?.label ?? id}>{instance?.label ?? id}</strong><small>{instance ? `${instanceRuntimeLabel(instance)} · ${AVAILABILITY[instance.availability]}` : '正在读取…'}</small></span></div>; }) : <p>自动安排：由主控分工。</p>}
      <TextButton onClick={onSetup} disabled={!connected || locked}>调整团队</TextButton>
    </section>}

    {hasAuthorization && <div className="project-authority"><span>{turnUsage(project.authorization)}</span><TextButton onClick={onAuthorization} disabled={!connected || locked}>用量设置</TextButton></div>}
    {(project.reported_budget?.limits.tokens != null || project.reported_budget?.limits.cost_usd != null) && <ReportedBudgetSummary budget={project.reported_budget} compact/>}
    {showStop && stoppable && <Button size="sm" variant="danger-quiet" className="collab-danger" onClick={onStopProject} disabled={!connected || controlLocked}>{project.conversation_id ? '停止此对话' : '停止整个项目'}</Button>}
  </>;
}

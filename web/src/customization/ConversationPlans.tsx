import { useCallback, useEffect, useRef, useState } from 'react';
import { AlertCircle, Check, ChevronRight, FileText, ListChecks, RefreshCw } from 'lucide-react';
import { ApiClient, asApiError, type ApiError } from '../api';
import { usePushDrivenRefresh } from '../events/serviceEventStream';
import { IconButton, TextButton } from '../ui';
import { ErrorNotice } from '../settings/ErrorNotice';
import { useLatest } from '../chat/useCommand';
import { instanceName } from '../chat/labels';
import { workerState } from '../chat/workerState';
import AgentAvatar from '../chat/AgentAvatar';
import type { AgentInstance, Approval, WorkerCard } from '../chat/types';
import RecordedPlanDialog from './RecordedPlanDialog';
import RunOutputsDialog, { type RunOutputsTarget } from '../materials/RunOutputsDialog';
import type { PlanView } from './types';
import { workerHasRunningTurn, type CollaborationTask } from '../chat/collaborationTasks';
import { conversationPlanScope, type ConversationPlanIndex } from '../chat/collaborationPlans';
import { activityLine } from '../chat/transcript/presentation';
import RuntimeActivityNotice from '../chat/RuntimeActivityNotice';
import { canObserveWorker } from '../chat/runtimeActivity';
import type { ProjectSnapshot } from '../chat/types';

export type ConversationPlansProps = { api: ApiClient; projectId: string; instances: AgentInstance[]; workers: WorkerCard[]; approvals: Approval[]; connected: boolean; active: boolean; locked: boolean; selectedPlanId?: string | null; onSelectPlan?: (id: string) => void; onApproval: (approval: Approval) => void; onTask: (id: string) => void; onFailure: (error: ApiError) => void;
  onIndex?: (index: ConversationPlanIndex) => void; condensed?: boolean; onShowFullPlan?: () => void;
  taskFacts?: CollaborationTask[]; project?: ProjectSnapshot; activityConnected?: boolean;
  onOpenWorker?: (worker: WorkerCard) => void; onOpenOutputs?: (taskId: string, runId: string) => void;
};

export default function ConversationPlans(props: ConversationPlansProps) {
  return <Plans key={conversationPlanScope(props.projectId, props.api.conversationId)} {...props}/>;
}

function Plans({ api, projectId, instances, workers, approvals, connected, active, locked, selectedPlanId, onSelectPlan, onApproval, onTask, onFailure, onIndex, condensed = false, onShowFullPlan, taskFacts, project, activityConnected = false, onOpenWorker, onOpenOutputs }: ConversationPlansProps) {
  const [plans, setPlans] = useState<PlanView[] | null>(null); const [error, setError] = useState('');
  const [loading, setLoading] = useState(false); const [focusedId, setFocusedId] = useState<string | null>(null);
  const [selected, setSelected] = useState<PlanView | null>(null);
  const [outputs, setOutputs] = useState<RunOutputsTarget | null>(null);
  const generation = useRef(0); const flight = useRef(false); const apiRef = useLatest(api); const failure = useLatest(onFailure);
  const indexConsumer = useLatest(onIndex); const scope = conversationPlanScope(projectId, api.conversationId);
  const load = useCallback(async () => {
    if (!active || !connected || flight.current) return;
    const request = generation.current; flight.current = true; setLoading(true);
    try {
      const response = await api.plans(projectId);
      if (request !== generation.current || apiRef.current !== api) return;
      setPlans(current => response.items.map(plan => {
        const previous = current?.find(item => item.plan_id === plan.plan_id);
        return previous && BigInt(previous.version) > BigInt(plan.version) ? previous : plan;
      })); setError('');
      setFocusedId(current => response.items.some(plan => plan.plan_id === current) ? current : response.items.find(plan => plan.state === 'materialized')?.plan_id ?? response.items[0]?.plan_id ?? null);
    } catch (value) { if (request === generation.current && apiRef.current === api) { const error = asApiError(value); setError(error.message); failure.current(error); } }
    finally { if (request === generation.current) { flight.current = false; setLoading(false); } }
  }, [active, connected, api, projectId, apiRef, failure]);
  useEffect(() => {
    generation.current++; flight.current = false; setLoading(false);
    return () => { generation.current++; flight.current = false; };
  }, [load, active, connected]);
  usePushDrivenRefresh({
    enabled: active && connected,
    scopeKey: load,
    onRefresh: load,
    topics: ['conversation', 'projects'],
    match: (topic, payload) => {
      if (topic === 'resync') return true;
      if (topic === 'conversation') {
        const p = payload as { project_id: string; conversation_id?: string };
        return p.project_id === projectId && (!api.conversationId || !p.conversation_id || p.conversation_id === api.conversationId);
      }
      if (topic === 'projects') {
        const target = (payload as { project_id?: string }).project_id;
        return !target || target === projectId;
      }
      return false;
    },
    debounceMs: 500,
    liveFallbackMs: 45_000,
    fallbackMs: 5_000,
  });
  const pending = (plan: PlanView) => approvals.find(item => item.kind === 'plan' && item.proposed_plan?.plan_id === plan.plan_id);
  const focused = plans?.find(plan => plan.plan_id === (selectedPlanId ?? focusedId)) ?? plans?.find(plan => plan.plan_id === focusedId);
  useEffect(() => { indexConsumer.current?.({ scope, items: plans, selectedPlanId: focused?.plan_id ?? null }); }, [scope, plans, focused?.plan_id, indexConsumer]);
  function choose(id: string) { setFocusedId(id); onSelectPlan?.(id); }
  const taskStates = new Map(workers.map(worker => [worker.task_id, worker]));
  const facts = new Map(taskFacts?.map(item => [item.worker.task_id, item]));
  const planWorkers = (plan: PlanView) => plan.definition.steps.map(step => {
    const task = plan.tasks.find(task => task.step_id === step.step_id);
    return task ? taskStates.get(task.task_id) : undefined;
  }).filter((task): task is WorkerCard => !!task);
  const known = focused ? planWorkers(focused) : [];
  const completed = known.filter(task => task.status === 'completed').length;
  const running = known.filter(task => facts.get(task.task_id)?.running ?? (workerHasRunningTurn(task) && !approvals.some(item => item.task_id === task.task_id)));
  const reviewing = known.filter(task => task.status === 'awaiting_review').length;
  const activeNames = [...new Set(running.map(task => instanceName(instances, task.instance_id, '协作助手')))];
  const current = selected && plans?.find(item => item.plan_id === selected.plan_id);
  if (plans?.length === 0 && !error && !selected) return null;
  return <section className="conversation-plans collab-section" aria-label="已记录的工作计划">
    <div className="collab-section-title"><h3><ListChecks size={15}/>工作计划</h3><IconButton label="刷新工作计划" icon={<RefreshCw size={14}/>} size="sm" disabled={!connected || loading} onClick={() => void load()}/></div>
    {error && <ErrorNotice compact tone="warning" role="status" summary="计划未更新，请重试。" detail={error}/>}
    {!plans && !error && <p className="choice-help" role="status">{loading ? '正在读取工作计划…' : '工作计划尚未载入。'}</p>}
    {!connected && plans && <p className="choice-help">连接恢复后更新计划。</p>}
    {focused && <>
      {(plans?.length ?? 0) > 1 ? <select className="conversation-plan-picker" aria-label="显示的工作计划" value={focused.plan_id} disabled={locked} onChange={event => choose(event.target.value)}>{plans!.map(plan => <option key={plan.plan_id} value={plan.plan_id}>{plan.definition.name} · {plan.definition.steps.length} 项</option>)}</select> : <h4 className="conversation-plan-title">{focused.definition.name}</h4>}
      <div className="conversation-plan-meta"><span data-plan-state={pending(focused) ? 'pending' : focused.state}>{pending(focused) ? '待确认' : focused.state === 'draft' ? '草稿' : '已安排'}</span><TextButton disabled={locked} aria-label={`查看计划：${focused.definition.name}`} onClick={() => setSelected(focused)}>计划详情</TextButton></div>
      {condensed ? <TextButton className="conversation-plan-return" disabled={locked} onClick={onShowFullPlan}>返回完整计划<ChevronRight size={14}/></TextButton> : <>
      {focused.state === 'materialized' && <div className="conversation-plan-progress"><span>{completed} / {focused.definition.steps.length} 项已完成{known.length < focused.definition.steps.length && ` · ${focused.definition.steps.length - known.length} 项状态待读取`}</span><progress aria-label="计划完成进度" max={focused.definition.steps.length} value={completed}/></div>}
      {(running.length > 0 || reviewing > 0) && <p className="conversation-plan-live">{running.length > 0 && <><strong>{running.length} 项运行中</strong><span>{activeNames.join('、')}</span></>}{reviewing > 0 && <span>{running.length ? '· ' : ''}{reviewing} 项待验收</span>}</p>}
      <ol className="conversation-plan-steps" aria-label="完整计划步骤">{focused.definition.steps.map((step, index) => {
        const taskId = focused.tasks.find(task => task.step_id === step.step_id)?.task_id;
        const worker = taskId ? taskStates.get(taskId) : undefined;
        const fact = taskId ? facts.get(taskId) : undefined;
        const state = fact?.state ?? (worker ? workerState(worker) : null);
        const title = worker && worker.current_revision > 1 ? worker.current_goal : step.title;
        const assigneeId = worker?.instance_id ?? focused.role_bindings[step.role_id];
        const assigneeInstance = assigneeId ? instances.find(item => item.instance_id === assigneeId) : undefined;
        const assignee = instanceName(instances, assigneeId, '尚未分配');
        const dependencies = step.depends_on.map(id => {
          const sourceTask = focused.tasks.find(value => value.step_id === id);
          const source = sourceTask && taskStates.get(sourceTask.task_id);
          return source && source.current_revision > 1 ? source.current_goal : focused.definition.steps.find(value => value.step_id === id)?.title || id;
        });
        const isRunning = running.some(item => item.task_id === taskId);
        const isDone = worker?.status === 'completed' || state?.tone === 'green';
        const isError = worker?.exit === 'failed' || worker?.turn_state === 'failed' || worker?.stage?.stage === 'failed';
        const isWarn = !isDone && (isError || state?.tone === 'amber' || worker?.status === 'needs_attention');
        const isActive = !isDone && !isWarn && (isRunning || state?.tone === 'teal');
        const nodeState = isDone ? 'done' : isActive ? 'active' : isWarn ? (isError ? 'error' : 'warn') : 'pending';
        const nodeClass = isDone ? 'is-done' : isActive ? 'is-active' : isWarn ? (isError ? 'is-warn is-error' : 'is-warn') : 'is-pending';
        const result = worker?.submitted && worker.submission_revision === worker.current_revision ? worker.summary?.trim() : undefined;
        const activity = isRunning ? fact?.run?.latest_activity : undefined;
        const hasResult = !!worker?.material_count || !!worker?.artifacts.length;
        const openWorker = () => worker?.run_id && onOpenWorker ? onOpenWorker(worker) : taskId ? onTask(taskId) : setSelected(focused);
        return <li key={step.step_id} data-active={isRunning || undefined} data-step-state={nodeState} data-plan-task={taskId}>
          <button className="conversation-plan-task" type="button" disabled={locked} aria-label={`${worker?.run_id && onOpenWorker ? '查看工作' : taskId ? '查看任务' : '查看计划步骤'}：${title}`} onClick={openWorker}>
            <span className={`conversation-plan-number conversation-plan-node ${nodeClass}`} aria-hidden="true">
              {isDone ? <Check size={11} strokeWidth={2.5}/> : isWarn ? <AlertCircle size={11} strokeWidth={2.2}/> : index + 1}
            </span>
            <span className="conversation-plan-step">
              <strong>{title}</strong>
              <small className="conversation-plan-step-meta">
                <span data-tone={state?.tone}>{state?.label ?? (focused.state === 'materialized' ? '状态待读取' : '待安排')}</span>
                <span className="conversation-plan-sep" aria-hidden="true">·</span>
                <span className="conversation-plan-assignee">
                  {assigneeInstance?.runtime && <AgentAvatar runtime={assigneeInstance.runtime} className="plan-step-avatar"/>}
                  <span>{assignee}</span>
                </span>
              </small>
              {dependencies.length > 0 && <small>前置：{dependencies.join('、')}</small>}
            </span>
          </button>
          {(result || activity || fact?.resultLabel || fact?.historical && worker?.submitted) && <div className="conversation-plan-current">
            {fact?.resultLabel && fact.resultLabel !== state?.label && <p>{fact.resultLabel}</p>}
            {fact?.historical && worker?.submitted && <p>已有旧要求的结果，新要求进展见任务详情。</p>}
            {result ? <p className="conversation-plan-result" title={result}>{result}</p> : activity && <p className="conversation-plan-activity" title={activityLine(activity, fact?.run?.turn_state ?? null, instances, workers)}>{activityLine(activity, fact?.run?.turn_state ?? null, instances, workers)}</p>}
          </div>}
          {fact?.run && project && worker && <div className="conversation-plan-current"><RuntimeActivityNotice state={fact.run.turn_state} lastActivityAt={fact.run.last_activity_at_ms} enabled={activityConnected && canObserveWorker(project, worker)}/></div>}
          {worker?.run_id && hasResult && <TextButton className="conversation-plan-outputs" disabled={locked} aria-label={`查看最近运行成果：${title}`} onClick={() => onOpenOutputs ? onOpenOutputs(worker.task_id, worker.run_id!) : setOutputs({ taskId: worker.task_id, runId: worker.run_id!, label: title })}><FileText size={13}/>查看成果</TextButton>}
        </li>;
      })}</ol>
      {(plans?.length ?? 0) > 1 && <div className="conversation-other-plans"><h4>其他计划</h4>{plans!.filter(plan => plan.plan_id !== focused.plan_id).map(plan => {
        const members = planWorkers(plan);
        const active = members.filter(worker => facts.get(worker.task_id)?.running ?? workerHasRunningTurn(worker)).length;
        const attention = members.filter(worker => facts.get(worker.task_id)?.attention).length;
        return <button type="button" key={plan.plan_id} disabled={locked} onClick={() => choose(plan.plan_id)}><span><strong>{plan.definition.name}</strong><small>{members.filter(worker => worker.status === 'completed').length} / {plan.definition.steps.length} 项完成{active > 0 && ` · ${active} 项进行中`}{attention > 0 && ` · ${attention} 项需关注`}</small></span><ChevronRight size={14}/></button>;
      })}</div>}
      </>}
    </>}
    {selected && <RecordedPlanDialog key={selected.plan_id} api={api} projectId={projectId} plan={selected} current={current ?? undefined} instances={instances} approvals={approvals} connected={connected} locked={locked} returnLabel={selected.state === 'materialized' ? '返回计划列表' : '返回对话'} onClose={() => setSelected(null)} onTask={onTask} onApproval={onApproval} onFailure={onFailure}/>}
    {outputs && <RunOutputsDialog api={api} projectId={projectId} target={outputs} connected={connected} onClose={() => setOutputs(null)} onFailure={onFailure} returnLabel="返回工作计划"/>}
  </section>;
}

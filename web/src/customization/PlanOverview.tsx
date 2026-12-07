import { useCallback, useEffect, useRef, useState } from 'react';
import { ArrowRight, RefreshCw } from 'lucide-react';
import { ApiClient, ApiError, asApiError, type TaskDetail } from '../api';
import { mapWithConcurrency, usePushDrivenRefresh } from '../events/serviceEventStream';
import { Button, IconButton, ModalFooter, RequirementView, StatusBadge } from '../ui';
import { ErrorNotice } from '../settings/ErrorNotice';
import { instanceName } from '../chat/labels';
import { useLatest } from '../chat/useCommand';
import type { AgentInstance } from '../chat/types';
import { IntentView } from './DefinitionView';
import RunOutputsDialog, { type RunOutputsTarget } from '../materials/RunOutputsDialog';
import type { PlanView } from './types';
import { ContextSurface } from '../ui/ContextSurface';

/** A materialized plan keeps its creation facts; task state is read from the real task, never inferred from order. */
type Props = {
  api: ApiClient; projectId: string; plan: PlanView; instances: AgentInstance[]; connected: boolean;
  onClose: () => void; onOpenTask: (id: string) => void; onFailure: (error: ApiError) => void; returnLabel?: string;
  onOutputs?: (target: RunOutputsTarget) => void;
  embedded?: boolean; active?: boolean;
};
export default function PlanOverview(props: Props) {
  return <Overview key={JSON.stringify([props.projectId, props.api.conversationId, props.plan.plan_id])} {...props}/>;
}
function Overview({ api, projectId, plan, instances, connected, onClose, onOpenTask, onFailure, onOutputs, returnLabel = '返回计划列表', embedded = false, active = true }: Props) {
  const [tasks, setTasks] = useState<Record<string, TaskDetail>>({}); const [errors, setErrors] = useState<Record<string, string>>({}); const [reading, setReading] = useState(false);
  const [outputs, setOutputs] = useState<RunOutputsTarget | null>(null);
  const request = useRef(0); const flight = useRef(false); const failure = useLatest(onFailure);
  const load = useCallback(async () => {
    if (!connected || !active || flight.current || document.visibilityState === 'hidden') return;
    const generation = request.current; flight.current = true; setReading(true);
    const uniqueTaskIds = [...new Set(plan.tasks.map(item => item.task_id))];
    await mapWithConcurrency(uniqueTaskIds, 4, async taskId => {
      if (generation !== request.current) return;
      try {
        const task = await api.forProject(projectId).task(taskId);
        if (task.id !== taskId || task.project_id !== projectId) throw new ApiError('plan_task_mismatch', '返回的任务不属于此计划的项目，请重新读取。', 409);
        if (generation === request.current) {
          setTasks(current => { const old = current[taskId]; return old && BigInt(old.version) > BigInt(task.version) ? current : { ...current, [taskId]: task }; });
          setErrors(current => { const next = { ...current }; delete next[taskId]; return next; });
        }
      } catch (error) {
        if (generation === request.current) { const next = asApiError(error); setErrors(current => ({ ...current, [taskId]: next.message })); failure.current(next); }
      }
    });
    if (generation === request.current) { flight.current = false; setReading(false); }
  }, [api, projectId, plan, connected, active, failure]);
  useEffect(() => {
    request.current++; flight.current = false; setReading(false);
    return () => { request.current++; flight.current = false; };
  }, [load, connected]);
  usePushDrivenRefresh({
    enabled: connected && active,
    scopeKey: load,
    onRefresh: load,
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
    debounceMs: 600,
    liveFallbackMs: 45_000,
    fallbackMs: 5_000,
  });
  const known = plan.tasks.map(item => tasks[item.task_id]).filter((item): item is TaskDetail => !!item);
  const stale = Object.keys(errors).length > 0 || !connected;
  return <><ContextSurface embedded={embedded} active={active} title={plan.definition.name} onClose={onClose} wide className="plan-overview-modal"><div className="modal-body plan-overview">
    <div className="plan-overview-heading"><p>计划 v{plan.version} · {plan.definition.steps.length} 项工作 · {plan.template_ref ? `模板 v${plan.template_ref.version}` : '自定义安排'}</p><IconButton size="xs" label="刷新任务进展" icon={<RefreshCw size={14}/>} busy={reading} disabled={!connected || reading} onClick={() => void load()}/></div>
    <p className="form-intro">任务要求、派发与验收在对应任务中处理；下方保留创建时的步骤关系。</p>
    <div className="plan-progress-summary" aria-label="计划任务概况"><span><strong>{known.filter(task => task.status !== 'completed' && task.status !== 'cancelled').length}</strong> 未完成</span><span><strong>{known.filter(task => task.status === 'completed').length}</strong> 已完成</span><span><strong>{known.filter(task => task.status === 'awaiting_review').length}</strong> 待验收</span>{known.some(task => task.status === 'cancelled') && <span><strong>{known.filter(task => task.status === 'cancelled').length}</strong> 已取消</span>}{known.length < plan.definition.steps.length && <span><strong>{plan.definition.steps.length - known.length}</strong> 尚未读到</span>}{stale && <span className="plan-stale">部分状态尚未刷新</span>}</div>
    <ol className="plan-task-list">{plan.definition.steps.map((step, index) => {
      const taskId = plan.tasks.find(item => item.step_id === step.step_id)?.task_id; const task = taskId ? tasks[taskId] : undefined; const error = taskId ? errors[taskId] : undefined;
      const pending = task?.customization?.dependencies.filter(item => !item.satisfied) ?? [];
      const role = plan.definition.roles.find(item => item.role_id === step.role_id);
      const goal = task?.current_revision.requirements.goal ?? step.requirements.goal;
      const run = task?.runs.at(-1);
      return <li key={step.step_id}><span className="plan-task-number">{index + 1}</span><article>
        <header><div>{step.title.trim() !== goal.trim() && <span className="plan-task-step">{step.title}</span>}<h3>{goal}</h3></div>{task && <StatusBadge status={task.status}/>}</header>
        <p className="plan-task-assignee">{role?.label || '角色名称未记录'} · 计划分配给 {instanceName(instances, plan.role_bindings[step.role_id], '原实例名称未载入')}{task && ` · 当前 r${task.current_revision.number}`}</p>
        {task?.customization ? <p className={`plan-task-dependencies${pending.length ? ' waiting' : ''}`}>{pending.length ? `新工作等待验收：${pending.map(item => `${item.title} r${item.current_revision}`).join('、')}` : task.customization.dependencies.length ? '当前依赖已验收，派发仍需另行授权' : '无前置验收依赖'}</p> : <p className="plan-task-dependencies">创建时的依赖：{step.depends_on.length ? step.depends_on.map(id => plan.definition.steps.find(item => item.step_id === id)?.title ?? '原步骤未找到').join('、') : '无前置依赖'}</p>}
        {error && <ErrorNotice tone="warning" compact summary={task ? '任务状态未刷新，显示上次读取的状态。' : '任务状态未刷新，请重试。'} detail={error}/>}
        {!task && !error && <p className="choice-help">{!taskId ? '未记录对应任务，请核对计划。' : reading ? '正在读取任务状态…' : '连接后可读取任务状态。'}</p>}
        <div className="plan-task-actions"><details><summary>创建时的要求与配置</summary><RequirementView value={step.requirements}/><p>验收：{step.review_policy === 'user_required' ? '必须由用户验收' : '主控或用户验收'}</p><IntentView value={step.execution}/></details>{task && run && <Button size="sm" variant="quiet" aria-label={`查看最近运行成果：${step.title}`} onClick={() => (onOutputs ?? setOutputs)({ taskId: task.id, runId: run.id, label: step.title })}>最近运行成果</Button>}{taskId && <Button size="sm" icon={<ArrowRight size={14}/>} onClick={() => onOpenTask(taskId)} aria-label={`打开任务 · ${task?.current_revision.requirements.goal ?? step.requirements.goal}`}>打开任务</Button>}</div>
      </article></li>;
    })}</ol>
  </div><ModalFooter><Button onClick={onClose}>{returnLabel}</Button></ModalFooter></ContextSurface>{outputs && <RunOutputsDialog api={api} projectId={projectId} target={outputs} connected={connected} onClose={() => setOutputs(null)} onFailure={onFailure} returnLabel="返回计划详情"/>}</>;
}

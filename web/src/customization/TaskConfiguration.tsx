import { useEffect, useRef, useState } from 'react';
import TechnicalDetails from '../chat/TechnicalDetails';
import { ApiClient, newId, type ApiError, type Run, type TaskDetail } from '../api';
import { Modal } from '../ui';
import CommandNotice from '../chat/CommandNotice';
import CommandAuthentication from '../chat/CommandAuthentication';
import { useCommand, useLatest } from '../chat/useCommand';
import { IntentView } from './DefinitionView';
import type { ExecutionPreview } from './types';
import { RunFineRules } from './FineRules';
import EffectiveConfiguration from '../execution/EffectiveConfiguration';
import { RunGovernanceFacts } from '../execution/ExecutionFacts';
import RunToolEvidence from '../execution/RunToolEvidence';

export function TaskSourceFacts({ task, onOpenTask }: { task: TaskDetail; onOpenTask?: (id: string) => void }) {
  const source = task.customization; if (!source) return null;
  return <section className="task-customization"><h3>计划来源与当前执行前提</h3><p>{source.template_ref ? `模板 v${source.template_ref.version}` : '项目内定义'} · 计划 v{source.plan_version}</p><TechnicalDetails values={{ '模板 ID': source.template_ref?.template_id, '计划 ID': source.plan_id, '步骤 ID': source.step_id }}/><p>角色：{source.role.label} · {source.review_policy === 'user_required' ? '正式验收决定必须由用户作出，主控仍可汇总与提出建议。' : '由主控或用户按完成标准验收。'}</p>{source.role.instructions && <p>{source.role.instructions}</p>}
    {source.dependencies.length ? <ul className="dependency-facts">{source.dependencies.map(dependency => <li key={dependency.task_id}>{onOpenTask ? <button className="text-button" onClick={() => onOpenTask(dependency.task_id)}>{dependency.title}</button> : <strong>{dependency.title}</strong>} · 当前 r{dependency.current_revision} · {dependency.satisfied ? '当前修订已验收' : '当前修订尚未验收，新工作等待依赖'}<details><summary>依赖记录</summary><p>任务 <code>{dependency.task_id}</code> · 步骤 <code>{dependency.step_id}</code></p>{dependency.acceptance_id && <p>验收记录：{dependency.acceptance_id}</p>}</details></li>)}</ul> : <p>无前置依赖。</p>}
    <details><summary>创建任务时的配置意图</summary><IntentView value={source.execution}/></details><p>依赖满足只开放派发资格，不自动授权或执行。任务要求变更仍使用修订入口。</p></section>;
}

export function DispatchConfigurationPreview({ value, instanceLabel }: { value: ExecutionPreview; instanceLabel?: string }) {
  return <section className="task-customization" aria-label="本次派发配置预览"><h3>本次派发将使用的配置</h3><p>执行实例：{instanceLabel || '助手名称未记录'} · {value.expected_configuration ? `实例 v${value.expected_configuration.instance_version} · ${value.expected_configuration.mode === 'fine' ? '精细模式' : '自动模式'}` : '配置版本尚未确认'}</p><EffectiveConfiguration model={value.model} tools={value.tools}/>{(value.per_run_max_turns !== null || value.project_turns_remaining !== null) && <p>本次运行：{value.per_run_max_turns === null ? '不限轮次' : `最多 ${value.per_run_max_turns} 轮`} · 此对话：{value.project_turns_remaining === null ? '不限轮次' : `剩余 ${value.project_turns_remaining} 轮`}</p>}{value.blockers.map(blocker => <p className="notice warning" key={blocker.code}>{blocker.message}</p>)}</section>;
}

export function RunConfiguration({ task, run, api, connected, onSaved, onFailure, onOpenTask, onPendingChange }: { task: TaskDetail; run: Run; api?: ApiClient; connected?: boolean; onSaved?: (task: TaskDetail) => void; onFailure?: (error: ApiError) => void; onOpenTask?: (id: string) => void; onPendingChange?: (pending: boolean) => void }) {
  const [budget, setBudget] = useState(false); const snapshot = run.execution_snapshot;
  const pendingChange = useLatest(onPendingChange);
  useEffect(() => { pendingChange.current?.(budget); return () => pendingChange.current?.(false); }, [budget, pendingChange]);
  const hasBudget = !!snapshot || !!run.dispatch_selection || typeof run.authorized_turn_limit === 'number';
  const canGrant = typeof run.authorized_turn_limit === 'number' && run.authorized_turn_limit < 10000 && !run.exit && !run.withdrawal;
  return <>{snapshot && <details className="run-configuration"><summary>派发时的执行配置</summary><p>{snapshot.instance.label} · {snapshot.instance.runtime} · 实例 v{snapshot.instance.version} · {snapshot.mode === 'fine' ? '精细模式' : '自动模式'}</p><p>角色：{snapshot.role.label} · {snapshot.role.instructions}</p><p>{snapshot.template_ref ? `模板 v${snapshot.template_ref.version}` : '项目内定义'} · 计划 v{snapshot.plan_version}</p><TechnicalDetails values={{ '模板 ID': snapshot.template_ref?.template_id, '计划 ID': snapshot.plan_id, '步骤 ID': snapshot.step_id }}/><EffectiveConfiguration model={snapshot.model} tools={snapshot.tools}/>{(snapshot.per_run_max_turns !== null || snapshot.project_max_turns_at_dispatch > 0) && <p>本次运行上限：{snapshot.per_run_max_turns ?? '不限'} · 此对话总上限：{snapshot.project_max_turns_at_dispatch || '不限'}</p>}
      {snapshot.dependencies.length > 0 && <ul className="dependency-facts">{snapshot.dependencies.map(dependency => { const title = task.customization?.dependencies.find(item => item.task_id === dependency.task_id)?.title || '依赖任务名称未记录'; return <li key={dependency.task_id}>{onOpenTask ? <button className="text-button" onClick={() => onOpenTask(dependency.task_id)}>{title}</button> : <strong>{title}</strong>} · 当时采用 r{dependency.revision}<TechnicalDetails values={{ '任务 ID': dependency.task_id, '验收 ID': dependency.acceptance_id }}/></li>; })}</ul>}
    </details>}<RunGovernanceFacts task={task} run={run}/><RunToolEvidence key={run.id} run={run}/><RunFineRules run={run}/>
    {run.dependency_premise_changed && <p className="notice warning">上游当前前提已变化。本运行保留原依赖验收快照，不会自动取消或重跑；新的工作需重新满足依赖。</p>}
    {hasBudget && <div className="task-customization"><p>本次运行已准入原生输入：{run.admitted_turns ?? '未知'} · 当前获准上限：{run.authorized_turn_limit ?? '不设运行轮次上限'}</p>{run.turn_budget_exhausted && !run.withdrawal && <p className="notice warning">本次运行输入轮次已用完，新输入等待预算授权；已有运行与待投递材料保留，不表示进程已停止或任务已完成。</p>}
      {!!run.budget_grants?.length && <details><summary>追加预算授权记录</summary><ul>{run.budget_grants.map(grant => <li key={grant.command_id}>{grant.previous_limit} → {grant.new_limit} 轮 · {grant.reason}</li>)}</ul></details>}
      {canGrant && api && onSaved && onFailure && <button className="button secondary small" disabled={!connected} onClick={() => setBudget(true)}>追加本次运行轮次额度</button>}
    </div>}
    {budget && api && onSaved && onFailure && <RunBudgetDialog api={api} task={task} runId={run.id} connected={!!connected} onClose={() => setBudget(false)} onSaved={next => { setBudget(false); onSaved(next); }} onFailure={onFailure}/>}
  </>;
}

function RunBudgetDialog({ api, task, runId, connected, onClose, onSaved, onFailure }: { api: ApiClient; task: TaskDetail; runId: string; connected: boolean; onClose: () => void; onSaved: (task: TaskDetail) => void; onFailure: (error: ApiError) => void }) {
  const apiRef = useLatest(api); const command = useCommand(onFailure); const [base, setBase] = useState(task); const [latest, setLatest] = useState<TaskDetail | null>(null);
  const conflictHeading = useRef<HTMLHeadingElement>(null);
  useEffect(() => { if (latest) conflictHeading.current?.focus(); }, [latest]);
  const run = base.runs.find(item => item.id === runId)!; const limit = run.authorized_turn_limit!;
  const [nextLimit, setNextLimit] = useState(limit + 1); const [reason, setReason] = useState('');
  const valid = Number.isInteger(nextLimit) && nextLimit > limit && nextLimit <= 10000 && !!reason.trim() && !run.exit && !run.withdrawal;
  function save() { if (!connected || command.locked || command.conflict || latest || !valid) return; const body = { command_id: newId('command'), expected_version: base.version, expected_limit: limit, new_limit: nextLimit, reason: reason.trim() }; command.execute(() => apiRef.current.grantRunBudget(base.id, runId, body), response => onSaved(response.task)); }
  return <Modal title="追加本次运行轮次额度" onClose={onClose} closeDisabled={command.locked}><form className="editor-form" onSubmit={event => { event.preventDefault(); save(); }}><div className="modal-body">
    <p className="form-intro">仅提高本次运行的原生输入上限，不增加项目总授权、不解除暂停，也不改写派发快照。</p><p>已准入 {run.admitted_turns ?? '未知'} 轮 · 当前上限 {limit} 轮</p>
    <fieldset className="form-fields" disabled={command.locked}><label className="field">新的总轮次上限<input data-autofocus type="number" min={limit + 1} max={10000} value={nextLimit} onChange={event => setNextLimit(Number(event.target.value))}/></label><label className="field">追加授权原因<textarea rows={3} value={reason} onChange={event => setReason(event.target.value)}/></label></fieldset>
    <CommandNotice command={command} connected={connected || command.uncertain} onReview={async () => setLatest(await apiRef.current.task(task.id))}/><CommandAuthentication error={command.error}/>
    {latest && <section className="conflict-review panel sunken"><h3 ref={conflictHeading} tabIndex={-1}>当前预算授权</h3><p>当前获准上限：{latest.runs.find(item => item.id === runId)?.authorized_turn_limit ?? '无运行上限'} · 任务版本 {latest.version}</p><button type="button" className="button secondary" onClick={() => { setBase(latest); setLatest(null); command.clear(); }}>保留当前编辑</button></section>}
    {run.exit && <p className="notice warning">此运行已结束，不再追加额度；已有记录保留。</p>}
    {run.withdrawal && <p className="notice warning">此派发已撤回，不再为原运行追加额度。</p>}
    </div><footer className="modal-footer"><button type="button" className="button secondary" disabled={command.locked} onClick={onClose}>返回</button><button className="button primary" disabled={!connected || command.locked || command.conflict || !!latest || !valid}>保存追加授权</button></footer></form></Modal>;
}

import type { Run, TaskDetail } from '../api';
import type { AgentInstance } from '../chat/types';
import { instanceName, modeLabel, runtimeLabel } from '../chat/labels';
import TechnicalDetails from '../chat/TechnicalDetails';
import EffectiveConfiguration from './EffectiveConfiguration';
import type { DispatchRulePreview, DispatchSelection, ExecutionPolicyState, RunSideEffectCheck } from './types';
import { sourceActionLabel } from '../chat/InstanceSourceDialog';
import { dispatchBlockerMessage } from './dispatchBlockers';

export const TERMINAL_LABELS = { succeeded: '正常退出', failed: '失败退出', interrupted: '已中断', withdrawn: '已撤回' };
export function terminalState(run: Run | undefined) { return run?.withdrawal ? 'withdrawn' as const : run?.exit ?? null; }
export function currentRetryCheck(run: Run | undefined) {
  const check = run?.side_effect_checks?.at(-1); if (!run || !check || check.conclusion !== 'safe_to_retry' || check.run_id !== run.id) return null;
  const state = check.observed_state;
  return state.terminal === terminalState(run) && state.dispatched_revision === run.dispatched_revision && state.delivered === run.delivered && state.started === run.started
    && state.adopted_revisions.length === run.adopted_revisions.length && state.adopted_revisions.every((revision, index) => revision === run.adopted_revisions[index]) ? check : null;
}

export function RetryAllowance({ value }: { value: ExecutionPolicyState }) {
  return <p className="execution-policy-state">自动重试上限 {value.policy?.authorized_retry_limit ?? 0} 次 · 历史重试 {value.used_retries} 次 · 剩余 {value.remaining_retries} 次</p>;
}

const CANDIDATE_LABELS = { selected: '本次选择', confirmed_unavailable: '已确认不可用', incompatible: '配置不兼容', needs_check: '需要核对' };
const PREVIEW_LABELS = { selected: '本次派发预览', common_blocked: '派发条件未满足', needs_check: '需核对后再选择', no_candidate: '没有可用候选' };
export function DispatchPreviewFacts({ value, instances = [], onConfigure, configureDisabled = false }: { value: DispatchRulePreview; instances?: AgentInstance[]; onConfigure?: (instance: AgentInstance, opener: HTMLElement) => void; configureDisabled?: boolean }) {
  return <section className="execution-section" aria-label="本次派发预览"><h3>{PREVIEW_LABELS[value.status]}</h3>
    {value.blockers.map((blocker, index) => <p className="notice warning" key={`${blocker.code}-${index}`}>{dispatchBlockerMessage(blocker)}</p>)}
    {!!value.candidates.length && <ol className="execution-candidates">{value.candidates.map(candidate => { const instance = instances.find(item => item.instance_id === candidate.instance_id); return <li key={candidate.instance_id}><strong>{value.selection?.instance.instance_id === candidate.instance_id ? value.selection.instance.label : instanceName(instances, candidate.instance_id)}</strong> · {CANDIDATE_LABELS[candidate.status]}{candidate.reason && <p>{candidate.reason}</p>}{onConfigure && instance && <button type="button" className="text-button" disabled={configureDisabled} onClick={event => onConfigure(instance, event.currentTarget)}>{sourceActionLabel(instance.runtime)}<span className="sr-only"> · {instance.label}</span></button>}</li>; })}</ol>}
    {value.selection && <SelectionFacts value={value.selection} instances={instances}/>}
  </section>;
}

export function SelectionFacts({ value, instances = [] }: { value: DispatchSelection; instances?: AgentInstance[] }) {
  const source = value.native_configuration_source === 'owned_instance_profile' ? '本实例的 Lab 登记配置' : value.native_configuration_source;
  return <div className="execution-selection"><p className="execution-selected-name"><strong>{value.instance.label}</strong> · {runtimeLabel(value.instance.runtime)} · 实例 v{value.instance.version}</p>
    <p>{modeLabel(value.mode)} · 任务策略 v{value.policy_version} · {value.rule_ref ? `规则 v${value.rule_ref.version}` : '本次指定助手'}</p>
    <EffectiveConfiguration model={value.model} tools={value.tools}/>
    <dl className="configuration-facts">{value.per_run_max_turns !== null && <div><dt>每次运行上限</dt><dd>{value.per_run_max_turns} 轮</dd></div>}{value.project_max_turns_at_dispatch > 0 && <div><dt>本对话总上限</dt><dd>{value.project_max_turns_at_dispatch} 轮</dd></div>}<div><dt>配置来源</dt><dd>{source}</dd></div></dl>
    {!!value.skipped_candidates.length && <section className="execution-skipped"><h4>本次跳过的候选</h4><ol>{value.skipped_candidates.map(item => <li key={item.instance_id}><strong>{instanceName(instances, item.instance_id)}</strong> · {item.kind === 'confirmed_unavailable' ? '已确认不可用' : '配置不兼容'}<p>{item.reason}</p><TechnicalDetails values={{ '助手 ID': item.instance_id }}/></li>)}</ol></section>}
    <TechnicalDetails values={{ '助手 ID': value.instance.instance_id, '规则 ID': value.rule_ref?.rule_id, '原生配置来源标识': value.native_configuration_source }}/>
  </div>;
}

export function SideEffectCheckFacts({ check }: { check: RunSideEffectCheck }) {
  const state = check.observed_state;
  return <article className="execution-check-facts"><strong>{check.conclusion === 'safe_to_retry' ? '已核对：允许申请重试' : '仍需处理已有影响'}</strong>
    <p>核对者：{check.checker.role === 'User' ? '用户' : typeof check.checker.role === 'object' && 'Coordinator' in check.checker.role ? '主控' : '已认证的执行主体'}</p>
    <p>核对时：{TERMINAL_LABELS[state.terminal]} · {state.started ? '已确认开始' : '未确认开始'} · {state.delivered ? '输入已确认送达' : '输入未确认送达'}</p>
    <p>派发要求 r{state.dispatched_revision} · 采用要求 {state.adopted_revisions.length ? state.adopted_revisions.map(item => `r${item}`).join('、') : '尚未确认'}</p>
    <ul>{check.evidence.map((item, index) => <li key={index}>{item}</li>)}</ul>
    {!!state.unconfirmed_inputs.length && <details><summary>核对时仍未确认的输入（{state.unconfirmed_inputs.length}）</summary><ul>{state.unconfirmed_inputs.map(input => <li key={`${input.message_id}-${input.attempt}`}>输入 {input.message_id} · 尝试 {input.attempt} · {input.state}</li>)}</ul></details>}
    <TechnicalDetails values={{ '核对 ID': check.check_id, '运行 ID': check.run_id, '核对主体': check.checker.subject }}/>
  </article>;
}

export function RunGovernanceFacts({ task, run }: { task: TaskDetail; run: Run }) {
  if (!run.reason && !run.dispatch_selection && !run.side_effect_checks?.length) return null;
  const reason = run.reason;
  const after = reason?.kind === 'retry' ? task.runs.findIndex(item => item.id === reason.after) : -1;
  return <section className="run-configuration execution-history" aria-label="分工与重试记录">
    {run.reason?.kind === 'initial' && <p>首次运行</p>}
    {run.reason?.kind === 'retry' && <><p><strong>重试运行</strong>{after >= 0 ? ` · 接续第 ${after + 1} 次运行` : ''}</p><p>{run.reason.reason}</p><TechnicalDetails values={{ '前一运行 ID': run.reason.after }}/></>}
    {run.dispatch_selection && <details><summary>本次冻结的分工与配置</summary><SelectionFacts value={run.dispatch_selection}/></details>}
    {!!run.side_effect_checks?.length && <details><summary>副作用核对记录（{run.side_effect_checks.length}）</summary>{run.side_effect_checks.map(check => <SideEffectCheckFacts key={check.check_id} check={check}/>)}</details>}
  </section>;
}

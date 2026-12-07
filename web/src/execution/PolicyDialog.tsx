import { useEffect, useRef, useState } from 'react';
import { ApiClient, asApiError, newId, type ApiError, type CommandResponse, type TaskDetail } from '../api';
import { Modal, RequirementView } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import CommandNotice from '../chat/CommandNotice';
import CommandAuthentication from '../chat/CommandAuthentication';
import { useCommand, useLatest } from '../chat/useCommand';
import { instanceName } from '../chat/labels';
import type { AgentInstance } from '../chat/types';
import type { DispatchRule, ExecutionPolicyState, TaskExecutionPolicy } from './types';
import { RetryAllowance } from './ExecutionFacts';
import RuleEditor from './RuleEditor';
import PinnedResourceSelection from '../resources/PinnedResourceSelection';
import type { ToolSelection } from '../customization/types';

function keyOf(rule: TaskExecutionPolicy['rule_ref']) { return rule ? JSON.stringify(rule) : ''; }
function ruleFromKey(key: string): TaskExecutionPolicy['rule_ref'] { return key ? JSON.parse(key) : null; }

export default function PolicyDialog({ api, projectId, task, connected, onClose, onSaved, onFailure }: {
  api: ApiClient; projectId: string; task: TaskDetail; connected: boolean;
  onClose: () => void; onSaved: (response: CommandResponse) => void; onFailure: (error: ApiError) => void;
}) {
  const apiRef = useLatest(api); const failure = useLatest(onFailure); const command = useCommand(onFailure); const hydrated = useRef(false);
  const [base, setBase] = useState(task); const [state, setState] = useState<ExecutionPolicyState | null>(task.execution_policy ?? null);
  const [rules, setRules] = useState<DispatchRule[]>([]); const [instances, setInstances] = useState<AgentInstance[]>([]);
  const [selected, setSelected] = useState(keyOf(task.execution_policy?.policy?.rule_ref ?? null));
  const [retries, setRetries] = useState(String(task.execution_policy?.policy?.authorized_retry_limit ?? 0));
  const [turns, setTurns] = useState(task.execution_policy?.policy?.per_run_max_turns?.toString() ?? '');
  const [tools, setTools] = useState<ToolSelection | null>(task.execution_policy?.policy?.tools ?? null);
  const [editing, setEditing] = useState<DispatchRule | 'new' | null>(null); const [reading, setReading] = useState(true); const [error, setError] = useState('');
  const [latest, setLatest] = useState<{ task: TaskDetail; state: ExecutionPolicyState } | null>(null);
  const [readGeneration, setReadGeneration] = useState(0);
  const [advanced, setAdvanced] = useState(false);
  const ruleOpener = useRef<HTMLElement | null>(null); const focusRuleReturn = useRef(false);
  useEffect(() => {
    if (editing || !focusRuleReturn.current) return;
    const frame = window.requestAnimationFrame(() => { ruleOpener.current?.focus(); focusRuleReturn.current = false; });
    return () => window.cancelAnimationFrame(frame);
  }, [editing]);
  function openRule(rule: DispatchRule | 'new', opener: HTMLElement) { ruleOpener.current = opener; setEditing(rule); }
  function closeRule() { focusRuleReturn.current = true; setEditing(null); }
  useEffect(() => {
    let active = true; setReading(true); setError('');
    Promise.all([api.forProject(projectId).taskExecutionPolicy(task.id), api.dispatchRules(projectId), api.instances(projectId)]).then(([nextState, nextRules, directory]) => {
      if (!active) return;
      setRules(nextRules.items); setInstances(directory.items);
      if (!hydrated.current) { hydrated.current = true; setState(nextState); setSelected(keyOf(nextState.policy?.rule_ref ?? null)); setRetries(String(nextState.policy?.authorized_retry_limit ?? 0)); setTurns(nextState.policy?.per_run_max_turns?.toString() ?? ''); setTools(nextState.policy?.tools ?? null); }
    }).catch(error => { if (active) { const next = asApiError(error); setError(next.message); failure.current(next); } }).finally(() => { if (active) setReading(false); });
    return () => { active = false; };
  }, [api, projectId, task.id, readGeneration, failure]);
  const selectedRef = ruleFromKey(selected); const selectedRule = rules.find(item => item.rule_id === selectedRef?.rule_id && item.version === selectedRef.version);
  const latestRule = rules.find(item => item.rule_id === selectedRef?.rule_id);
  const frozen = base.governed_authorizations?.some(item => !item.consumed_by && !item.revoked);
  const validAdvanced = retries !== '' && Number.isInteger(Number(retries)) && Number(retries) >= 0 && Number(retries) <= 10000 && (turns === '' || Number.isInteger(Number(turns)) && Number(turns) > 0 && Number(turns) <= 10000);
  const valid = validAdvanced && (tools?.kind !== 'inherit_plus_pinned' || tools.resources.length > 0);
  const dirty = !reading && !!state && (selected !== keyOf(state.policy?.rule_ref ?? null) || retries !== String(state.policy?.authorized_retry_limit ?? 0) || turns !== (state.policy?.per_run_max_turns?.toString() ?? '') || JSON.stringify(tools) !== JSON.stringify(state.policy?.tools ?? null));
  const advancedSummary = [selectedRef ? `${selectedRule?.definition.name ?? '已绑定规则'} · v${selectedRef.version}` : '手动指定助手', retries === '0' ? '不自动重试' : retries ? `重试上限 ${retries} 次` : '待填写重试上限', turns ? `每次 ${turns} 轮` : '沿用对话轮次预算'].join(' · ');
  function save() {
    if (!connected || reading || command.locked || command.conflict || latest || error || !state || !valid || frozen || tools?.kind === 'inherit_plus_pinned' && !tools.resources.length) return;
    const body = { command_id: newId('command'), expected_version: base.version, expected_policy_version: state.policy?.version ?? '0', policy: { rule_ref: selectedRef, authorized_retry_limit: Number(retries), per_run_max_turns: turns === '' ? null : Number(turns), ...(tools ? { tools } : {}) } };
    command.execute(() => apiRef.current.forProject(projectId).setTaskExecutionPolicy(base.id, body), onSaved);
  }
  async function readLatest() {
    const [nextTask, nextState, nextRules] = await Promise.all([apiRef.current.forProject(projectId).task(base.id), apiRef.current.forProject(projectId).taskExecutionPolicy(base.id), apiRef.current.dispatchRules(projectId)]);
    setLatest({ task: nextTask, state: nextState }); setRules(nextRules.items);
  }
  return <><div hidden={!!editing} inert={!!editing}><Modal title="执行设置" className="execution-dialog" onClose={onClose} closeDisabled={command.locked || !!editing} wide><form className="editor-form" onSubmit={event => { event.preventDefault(); save(); }}><div className="modal-body">
    <p className="form-intro">{base.current_revision.requirements.goal} · 当前要求 r{base.current_revision.number}</p>
    {reading && <p className="inline-loading">正在读取…</p>}
    {error && <ErrorNotice tone="error" role="alert" summary="执行设置没有载入，请重试。" detail={error}><button type="button" className="text-button" disabled={!connected || command.locked || reading} onClick={() => setReadGeneration(value => value + 1)}>重新读取</button></ErrorNotice>}
    <div className="form-fields">
    <label className="field">任务工具来源<select value={tools?.kind ?? 'plan'} disabled={reading || command.locked} onChange={event => setTools(event.target.value === 'plan' ? null : event.target.value === 'inherit' ? { kind: 'inherit' } : { kind: 'inherit_plus_pinned', resources: [] })}><option value="plan">沿用计划设置</option><option value="inherit">沿用原生工具策略</option><option value="inherit_plus_pinned">沿用原生＋附加手选资源</option></select></label>
    {tools?.kind === 'inherit_plus_pinned' && <PinnedResourceSelection api={api} value={tools.resources} disabled={reading || command.locked} onChange={resources => setTools({ kind: 'inherit_plus_pinned', resources })}/>}
    <details className="execution-advanced" open={advanced}>
      <summary onClick={event => { event.preventDefault(); setAdvanced(value => !value); }}><strong>高级执行设置</strong><span>{reading ? '正在读取…' : advancedSummary}</span>{dirty && <small>未保存</small>}</summary>
      <fieldset className="form-fields" disabled={reading || command.locked}>
      <label className="field">任务派工规则<select value={selected} onChange={event => setSelected(event.target.value)}><option value="">不绑定规则 · 手动指定助手</option>{selectedRef && !selectedRule && <option value={selected}>已绑定规则 · v{selectedRef.version}（历史版本）</option>}{rules.map(rule => <option key={rule.rule_id} value={keyOf({ rule_id: rule.rule_id, version: rule.version })}>{rule.definition.name} · v{rule.version}</option>)}</select></label>
      {selectedRule && <p className="choice-help">首选 {instanceName(instances, selectedRule.definition.primary_instance_id)}{selectedRule.definition.fallback_instance_ids.length ? `；备选 ${selectedRule.definition.fallback_instance_ids.map(id => instanceName(instances, id)).join(' → ')}` : '；无备选'}。{selectedRule.definition.allow_pre_start_fallback ? '执行前不可用时可按顺序启用备选。' : '不自动启用备选。'}</p>}
      <div className="execution-rule-actions"><button type="button" className="button secondary small" onClick={event => openRule('new', event.currentTarget)}>新建派工规则</button>{latestRule && <button type="button" className="button secondary small" onClick={event => openRule(latestRule, event.currentTarget)}>{selectedRule ? '编辑规则' : `编辑最新版 v${latestRule.version}`}</button>}</div>
      <div className="execution-field-pair"><label className="field">自动重试上限<input type="number" min={0} max={10000} required value={retries} onChange={event => setRetries(event.target.value)}/><span className="choice-help">默认 0。正数授权主控在现有权限内新增运行；历史重试不因改规则或修订清零。</span></label>
        <label className="field">每次运行的输入轮次上限<input type="number" min={1} max={10000} value={turns} onChange={event => setTurns(event.target.value)} placeholder="留空：沿用本对话预算"/><span className="choice-help">包含续轮与答复；不增加本对话总预算。{base.customization?.execution.per_run_max_turns != null && `计划另设 ${base.customization.execution.per_run_max_turns} 轮，取较小值。`}</span></label></div>
      </fieldset>
      {state && !state.used_retries && <RetryAllowance value={state}/>}
    </details>
    {!advanced && !validAdvanced && <p className="notice warning">请核对高级设置中的重试次数与轮次上限。<button type="button" className="text-button" onClick={() => setAdvanced(true)}>展开修改</button></p>}
    </div>
    {state && state.used_retries > 0 && <RetryAllowance value={state}/>}
    <p className="choice-help">保存后，在派发时核对并批准使用。</p>
    {frozen && <p className="notice warning">此任务还有未消费的冻结派发授权，请先返回撤回，再修改设置。</p>}
    <CommandNotice command={command} connected={connected || command.uncertain} onReview={readLatest}/><CommandAuthentication error={command.error}/>
    {latest && <section className="conflict-review panel sunken"><h3>当前已保存设置 · 任务版本 {latest.task.version}</h3><RequirementView value={latest.task.current_revision.requirements}/><p>策略 {latest.state.policy ? `v${latest.state.policy.version}` : '未启用'} · {latest.state.policy?.rule_ref ? `规则版本 ${latest.state.policy.rule_ref.version}` : '每次手动指定'} · 每次运行上限 {latest.state.policy?.per_run_max_turns ?? '沿用本对话预算'}</p><RetryAllowance value={latest.state}/><button type="button" className="button secondary" onClick={() => { setBase(latest.task); setState(latest.state); setLatest(null); command.clear(); }}>保留当前编辑</button></section>}
    </div><footer className="modal-footer"><button type="button" className="button secondary" onClick={onClose} disabled={command.locked}>返回</button><button className="button primary" disabled={!connected || reading || command.locked || command.conflict || !!latest || !!error || !state || !valid || !!frozen}>{command.busy ? '正在保存…' : '保存执行设置'}</button></footer></form></Modal></div>
    {editing && <RuleEditor api={api} projectId={projectId} initial={editing === 'new' ? undefined : editing} instances={instances} connected={connected} onClose={closeRule} onSaved={rule => { setRules(current => [...current.filter(item => item.rule_id !== rule.rule_id), rule]); setSelected(keyOf({ rule_id: rule.rule_id, version: rule.version })); closeRule(); }} onFailure={onFailure}/>}
  </>;
}

import { useEffect, useId, useRef, useState } from 'react';
import { ApiClient, asApiError, newId, type ApiError } from '../api';
import { Modal } from '../ui';
import { ErrorNotice } from '../settings/ErrorNotice';
import { AVAILABILITY, instanceRuntimeLabel } from '../chat/labels';
import { displayInstanceModel, effectiveInstanceModel } from '../chat/runtimeModel';
import CommandNotice from '../chat/CommandNotice';
import AgentCombobox from '../chat/AgentCombobox';
import { useCommand, useLatest } from '../chat/useCommand';
import type { AgentInstance, NativeProfileState, ProjectSnapshot } from '../chat/types';
import DefinitionEditor from './DefinitionEditor';
import DefinitionView, { IntentView } from './DefinitionView';
import { definitionIssues, newDefinition, normalizeDefinition, type DefinitionIssue } from './definition';
import { ConnectionHelp, type ConnectionHelpProps } from './TemplateEditor';
import type { PlanView, TemplateView } from './types';
import type { DispatchRule } from '../execution/types';

export default function PlanEditor({ api, project, instances, source, initial, onClose, onSaved, onFailure, ...connection }: ConnectionHelpProps & { api: ApiClient; project: ProjectSnapshot; instances: AgentInstance[]; source?: TemplateView; initial?: PlanView; onClose: () => void; onSaved: (value: PlanView) => void; onFailure: (error: ApiError) => void }) {
  const apiRef = useLatest(api); const command = useCommand(onFailure); const failure = useLatest(onFailure);
  const [base, setBase] = useState(initial); const [value, setValue] = useState(() => initial?.definition ?? source?.definition ?? newDefinition());
  const [bindings, setBindings] = useState(initial?.role_bindings ?? {}); const [pane, setPane] = useState<'definition' | 'mapping'>('definition');
  const [error, setError] = useState(''); const [issue, setIssue] = useState<DefinitionIssue | null>(null); const [latest, setLatest] = useState<PlanView | null>(null); const [profiles, setProfiles] = useState<Record<string, NativeProfileState>>({});
  const [profileErrors, setProfileErrors] = useState<Record<string, string>>({}); const [profileRetry, setProfileRetry] = useState(0); const id = useId(); const firstPane = useRef(true);
  const [rules, setRules] = useState<DispatchRule[]>([]);
  const [ruleRefs, setRuleRefs] = useState<Record<string, { rule_id: string; version: string }>>({});
  const [ruleException, setRuleException] = useState(false);
  const [ruleReadError, setRuleReadError] = useState('');
  const [ruleRefresh, setRuleRefresh] = useState(0);
  const missingRules = value.steps.filter(step => !ruleRefs[step.step_id]);
  useEffect(() => { setRuleException(false); }, [value, ruleRefs]);
  const mapping = useRef<HTMLElement>(null);
  const conflictHeading = useRef<HTMLHeadingElement>(null);
  useEffect(() => { if (latest) conflictHeading.current?.focus(); }, [latest]);
  useEffect(() => {
    let current = true;
    if (connection.connected) void api.dispatchRules(project.project_id).then(list => { if (current) { setRules(list.items); setRuleReadError(''); } }, failure => { if (current) setRuleReadError(asApiError(failure).message); });
    return () => { current = false; };
  }, [api, project.project_id, connection.connected, ruleRefresh]);
  const selectedInstances = [...new Set(value.roles.map(role => bindings[role.role_id]).filter(instanceId => instances.some(instance => instance.instance_id === instanceId)))].sort().join('\n');
  useEffect(() => {
    let active = true; setProfiles({}); setProfileErrors({});
    if (connection.connected) for (const instance of selectedInstances.split('\n').filter(Boolean)) void api.nativeProfile(project.project_id, instance).then(profile => {
      if (active) setProfiles(current => ({ ...current, [instance]: profile }));
    }, error => { if (active) { const next = asApiError(error); setProfileErrors(current => ({ ...current, [instance]: next.message })); failure.current(next); } });
    return () => { active = false; };
  }, [api, project.project_id, selectedInstances, failure, connection.connected, profileRetry]);
  // Clearing a field error must not steal focus from the field being corrected.
  useEffect(() => { if (firstPane.current) { firstPane.current = false; return; } if (!issue) document.getElementById(`${id}-pane`)?.focus(); }, [pane, id]);
  function valid() { const invalid = definitionIssues(value)[0] ?? null; setIssue(invalid); setError(''); if (invalid) setPane('definition'); return !invalid; }
  function next() { if (valid()) setPane('mapping'); }
  function save(materialize: boolean) {
    if (!connection.connected || command.locked || command.conflict || latest || base?.state === 'materialized') return;
    if (!valid()) return;
    if (materialize && project.require_dispatch_rule && missingRules.length && !ruleException) { setError('请为每个步骤选择派工规则，或勾选规则外例外。'); setPane('mapping'); return; }
    const roleBindings = Object.fromEntries(value.roles.filter(role => bindings[role.role_id]).map(role => [role.role_id, bindings[role.role_id]]));
    if (materialize && value.roles.some(role => !instances.some(instance => instance.instance_id === roleBindings[role.role_id]))) { setError('请为每个角色选择实例。'); setPane('mapping'); mapping.current?.querySelector<HTMLButtonElement>('[role="combobox"][data-unmapped="true"]')?.focus(); return; }
    const definition = normalizeDefinition(value); const planId = base?.plan_id ?? newId('plan'); const saveCommand = newId('command'); const materializeCommand = newId('command');
    const original = base; const templateRef = initial?.template_ref ?? (source ? { template_id: source.template_id, version: source.version } : null);
    const selectedRules = Object.fromEntries(value.steps.filter(step => ruleRefs[step.step_id]).map(step => [step.step_id, ruleRefs[step.step_id]]));
    const rulesBody = { ...(Object.keys(selectedRules).length ? { rule_refs: selectedRules } : {}), ...(ruleException && missingRules.length ? { rule_exception: true } : {}) };
    let persisted: PlanView | null = null;
    command.execute(async () => {
      if (!persisted) {
        persisted = original ? await apiRef.current.updatePlan(project.project_id, planId, { command_id: saveCommand, expected_version: original.version, definition, role_bindings: roleBindings })
          : await apiRef.current.createPlan(project.project_id, { command_id: saveCommand, plan_id: planId, template_ref: templateRef, definition, role_bindings: roleBindings });
        setBase(persisted);
      }
      return materialize ? apiRef.current.materializePlan(project.project_id, planId, { command_id: materializeCommand, expected_version: persisted.version, ...rulesBody }) : persisted;
    }, onSaved);
  }
  return <Modal title={`在 ${project.conversation_name ?? project.name} 使用计划`} className="customization-modal" onClose={onClose} closeDisabled={command.locked}><div className="editor-form"><div className="modal-body"><p className="form-intro">创建任务不会授权或启动 Agent。</p>
    <nav className="tabs plan-editor-tabs" aria-label="计划编辑步骤"><button type="button" className={pane === 'definition' ? 'active' : ''} aria-current={pane === 'definition' ? 'step' : undefined} disabled={command.locked} onClick={() => setPane('definition')}>1 · 步骤与要求</button><button type="button" className={pane === 'mapping' ? 'active' : ''} aria-current={pane === 'mapping' ? 'step' : undefined} disabled={command.locked} onClick={next}>2 · 分配助手</button><span className="plan-step-count">{value.steps.length} 项工作 · {value.roles.length} 个角色</span></nav>
    <h3 id={`${id}-pane`} tabIndex={-1} className="plan-pane-title">{pane === 'definition' ? '调整本次工作的步骤' : '将逻辑角色映射到当前项目'}</h3>
    {pane === 'definition' ? <DefinitionEditor api={api} value={value} onChange={next => { setValue(next); setIssue(null); }} issue={issue} disabled={command.locked || base?.state === 'materialized'}/> : <section ref={mapping} className="plan-role-mapping"><div className="plan-mapping-summary"><strong>{value.roles.filter(role => instances.some(instance => instance.instance_id === bindings[role.role_id])).length} / {value.roles.length} 个角色已分配</strong><span>{project.mode === 'fine' ? '精细模式' : '自动模式'}</span></div><p>不会从其他项目复制权限或会话。</p>{value.roles.map(role => {
      const instance = instances.find(item => item.instance_id === bindings[role.role_id]); const profile = instance ? profiles[instance.instance_id] : undefined;
      const profileError = instance ? profileErrors[instance.instance_id] : undefined;
      const steps = value.steps.filter(step => step.role_id === role.role_id); const selectedTools = steps.some(step => step.execution.tools.kind === 'selected');
      const resolvedModel = instance ? effectiveInstanceModel(instance) : null;
      return <section key={role.role_id}><div className="plan-role-title"><h4>{role.label}</h4><span>{steps.length} 项工作</span></div>{role.instructions && <p>{role.instructions}</p>}<AgentCombobox label={`${role.label}的执行实例`} value={bindings[role.role_id] ?? ''} triggerProps={{ 'data-unmapped': !instance, 'aria-invalid': !!error && !instance || undefined }} disabled={command.locked} onChange={next => { setError(''); setBindings(current => ({ ...current, [role.role_id]: next })); }} options={[{ id: '', name: '选择实例' }, ...(bindings[role.role_id] && !instance ? [{ id: bindings[role.role_id], name: '原实例已不在当前目录，请重新选择' }] : []), ...instances.map(item => ({ id: item.instance_id, name: item.label, runtime: item.runtime, detail: `${instanceRuntimeLabel(item)} · ${displayInstanceModel(item)} · ${AVAILABILITY[item.availability]}` }))]}/>
        {instance && <p className="choice-help">{resolvedModel ? `实例模型：${resolvedModel}` : '沿用默认模型，最终模型未知'} · {profile ? profile.configured ? '原生配置来源已登记' : '原生配置来源未登记' : profileError ? '实例能力未读到' : connection.connected ? '正在读取实例能力…' : '连接后读取实例能力'}</p>}
        {profileError && <ErrorNotice tone="warning" role="status" summary="实例能力读取失败，请重试。" detail={profileError}/>}
        {instance && (instance.availability !== 'available' || profile?.capabilities[project.mode] === false) && <ErrorNotice tone="warning" summary="实例当前不可启动，派发前需要处理。" detail={instance.detail ?? profile?.capabilities.reason}/>}
        {selectedTools && instance && (instance.runtime !== 'claude' || project.mode !== 'fine' || profile?.capabilities.fine === false) && <p className="notice warning">此角色的工具子集选择不受当前实例/模式支持，派发会被阻断。</p>}
        {steps.some(step => step.execution.tools.kind === 'inherit_plus_pinned') && instance && (instance.runtime !== 'codex' || project.mode !== 'automatic' || profile?.selection?.source.kind === 'direct_local') && <p className="notice warning">附加手选资源需自动模式与 Codex 的 Lab 私有档案，当前组合派发会被阻断。</p>}
        {steps.map(step => <details key={step.step_id}><summary>{step.title} · {step.review_policy === 'user_required' ? '用户验收' : '主控或用户验收'}</summary><IntentView value={step.execution}/><label className="field">本步骤的派工规则<select disabled={command.locked} value={ruleRefs[step.step_id] ? JSON.stringify(ruleRefs[step.step_id]) : ''} onChange={event => { const reference = event.target.value ? JSON.parse(event.target.value) : null; setRuleRefs(current => { const next = { ...current }; if (reference) next[step.step_id] = reference; else delete next[step.step_id]; return next; }); setRuleException(false); setError(''); }}><option value="">{project.require_dispatch_rule ? '选择规则或确认例外' : '普通派工 · 不引用规则'}</option>{ruleRefs[step.step_id] && !rules.some(rule => rule.rule_id === ruleRefs[step.step_id].rule_id && rule.version === ruleRefs[step.step_id].version) && <option value={JSON.stringify(ruleRefs[step.step_id])}>已选规则 · v{ruleRefs[step.step_id].version}</option>}{rules.map(rule => <option key={rule.rule_id} value={JSON.stringify({ rule_id: rule.rule_id, version: rule.version })}>{rule.definition.name} · v{rule.version}</option>)}</select></label></details>)}
      </section>;
    })}{instances.length === 0 && <p className="notice warning">当前项目还没有实例，可先保存草稿。</p>}{Object.keys(profileErrors).length > 0 && <button type="button" className="button secondary small" disabled={!connection.connected} onClick={() => setProfileRetry(value => value + 1)}>重试读取能力</button>}</section>}
    {pane === 'mapping' && project.require_dispatch_rule && missingRules.length > 0 && <label className="execution-checkbox"><input type="checkbox" disabled={command.locked} checked={ruleException} onChange={event => { setRuleException(event.target.checked); setError(''); }}/><span>我确认这些步骤作为本计划的规则外例外：{missingRules.map(step => step.title).join('、')}</span></label>}
    {ruleReadError && <ErrorNotice tone="warning" summary="派工规则读取失败，请重试。" detail={ruleReadError} action={<button type="button" className="text-button" disabled={!connection.connected || command.locked} onClick={() => setRuleRefresh(value => value + 1)}>重新读取</button>}/>}
    {error && <p className="notice error" role="alert">{error}</p>}<CommandNotice command={command} connected={connection.connected} onReview={base ? async () => setLatest(await apiRef.current.plan(project.project_id, base.plan_id)) : undefined}/>
    {latest && <section className="conflict-review panel sunken"><h3 ref={conflictHeading} tabIndex={-1}>最新计划 v{latest.version} · {latest.definition.name}</h3><DefinitionView value={latest.definition}/><dl>{latest.definition.roles.map(role => <div key={role.role_id}><dt>{role.label}</dt><dd>{instances.find(instance => instance.instance_id === latest.role_bindings[role.role_id])?.label ?? latest.role_bindings[role.role_id] ?? '尚未映射'}</dd></div>)}</dl>{latest.state === 'materialized' ? <button type="button" className="button secondary" onClick={() => onSaved(latest)}>查看已生成的任务</button> : <button type="button" className="button secondary" onClick={() => { setBase(latest); setLatest(null); command.clear(); }}>保留当前编辑</button>}</section>}
    <ConnectionHelp {...connection}/></div><footer className="modal-footer"><button type="button" className="button secondary" disabled={command.locked} onClick={onClose}>返回</button><button type="button" className="button secondary" disabled={!connection.connected || command.locked || command.conflict || !!latest} onClick={() => save(false)}>保存计划草稿</button>{pane === 'definition' ? <button type="button" className="button primary" disabled={command.locked} onClick={next}>下一步：映射实例</button> : <button type="button" className="button primary" disabled={!connection.connected || command.locked || command.conflict || !!latest} onClick={() => save(true)}>{command.busy ? '正在创建…' : `创建 ${value.steps.length} 项任务`}</button>}</footer></div></Modal>;
}

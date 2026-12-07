import { useEffect, useId, useRef, useState } from 'react';
import { ApiClient, asApiError, newId, type ApiError, type CommandResponse, type TaskDetail } from '../api';
import { Modal, RequirementView } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import CommandNotice from '../chat/CommandNotice';
import CommandAuthentication from '../chat/CommandAuthentication';
import AgentCombobox from '../chat/AgentCombobox';
import { useCommand, useLatest } from '../chat/useCommand';
import { instanceRuntimeLabel } from '../chat/labels';
import { displayInstanceModel } from '../chat/runtimeModel';
import type { AgentInstance } from '../chat/types';
import type { DispatchResourceDraft, DispatchRulePreview, DispatchSourceRequest } from './types';
import { sourceActionLabel } from '../chat/InstanceSourceDialog';
import { DispatchPreviewFacts, RetryAllowance, SideEffectCheckFacts, TERMINAL_LABELS, currentRetryCheck, terminalState } from './ExecutionFacts';
import SideEffectDialog from './SideEffectDialog';
import AuthorizationRevokeDialog from './AuthorizationRevokeDialog';
import PolicyDialog from './PolicyDialog';
import { hasDispatchAccessBlocker } from './dispatchBlockers';
import { initialDispatchReason } from './dispatchDefaults';
import DispatchResources, { AUTOMATIC_RESOURCES, dispatchResourceWrite } from '../resources/DispatchResources';

export type GovernanceSaveKind = 'policy' | 'side_effect_check' | 'authorization_revoke';

export default function GovernedDispatchDialog({ api, projectId, task, resourceDraft, onResourceChange, connected, onClose, onSaved, onGovernanceSaved, onFailure, active = true, onConfigureSource, onReviewAccess }: {
  api: ApiClient; projectId: string; task: TaskDetail; connected: boolean;
  onClose: () => void; onSaved: (response: CommandResponse) => void;
  onGovernanceSaved: (response: CommandResponse, kind: GovernanceSaveKind) => void; onFailure: (error: ApiError) => void;
  active?: boolean; onConfigureSource?: (request: DispatchSourceRequest) => void;
  onReviewAccess?: (onReturn: () => void) => void;
  resourceDraft?: DispatchResourceDraft; onResourceChange?: (value: DispatchResourceDraft) => void;
}) {
  const apiRef = useLatest(api); const failure = useLatest(onFailure); const command = useCommand(onFailure); const choiceId = useId(); const generation = useRef(0);
  const [localResources, setLocalResources] = useState(AUTOMATIC_RESOURCES);
  const resources = resourceDraft ?? localResources; const changeResources = onResourceChange ?? setLocalResources;
  const [base, setBase] = useState(task); const [latest, setLatest] = useState<TaskDetail | null>(null);
  const [instances, setInstances] = useState<AgentInstance[]>([]); const [directoryError, setDirectoryError] = useState(''); const [directoryGeneration, setDirectoryGeneration] = useState(0);
  const [choice, setChoice] = useState<'rule' | 'explicit'>(task.execution_policy?.policy?.rule_ref ? 'rule' : 'explicit'); const [instanceId, setInstanceId] = useState(task.customization?.default_instance_id ?? '');
  const [preview, setPreview] = useState<DispatchRulePreview | null>(null); const [reading, setReading] = useState(false); const [error, setError] = useState('');
  const [reason, setReason] = useState(initialDispatchReason(task)); const reasonEdited = useRef(false);
  const [checking, setChecking] = useState(false); const [revoking, setRevoking] = useState(false);
  const [editingPolicy, setEditingPolicy] = useState(false);
  const [previewCycle, setPreviewCycle] = useState(0); const attemptedPreview = useRef<string | null>(null);
  const policyOpener = useRef<HTMLButtonElement>(null); const focusPolicyReturn = useRef(false);
  const sourceOpener = useRef<HTMLElement | null>(null); const focusSourceReturn = useRef(false); const sourceFallback = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!active || !focusSourceReturn.current) return;
    const frame = requestAnimationFrame(() => { const opener = sourceOpener.current?.isConnected ? sourceOpener.current : sourceFallback.current; (opener instanceof HTMLButtonElement && opener.disabled ? opener.closest<HTMLElement>('[role="dialog"]') : opener)?.focus(); focusSourceReturn.current = false; });
    return () => cancelAnimationFrame(frame);
  }, [active]);
  useEffect(() => {
    if (editingPolicy || reading || !focusPolicyReturn.current) return;
    const frame = window.requestAnimationFrame(() => { const opener = policyOpener.current; (opener?.disabled ? opener.closest<HTMLElement>('[role="dialog"]') : opener)?.focus(); focusPolicyReturn.current = false; });
    return () => window.cancelAnimationFrame(frame);
  }, [editingPolicy, reading]);
  useEffect(() => {
    let active = true;
    api.instances(projectId).then(directory => { if (active) { setInstances(directory.items); setDirectoryError(''); } }).catch(error => { if (active) { const next = asApiError(error); setDirectoryError(next.message); failure.current(next); } });
    return () => { active = false; };
  }, [api, projectId, directoryGeneration, failure]);
  useEffect(() => {
    if (!active || !connected) { generation.current++; attemptedPreview.current = null; setReading(false); setPreview(null); }
    return () => { generation.current++; attemptedPreview.current = null; setReading(false); };
  }, [api, active, connected]);
  const policyState = base.execution_policy; const policy = policyState?.policy; const previous = base.runs.at(-1); const terminal = terminalState(previous);
  const check = previous?.side_effect_checks?.at(-1);
  const matchingCheck = currentRetryCheck(previous);
  const retryReady = !previous || !!terminal && !!matchingCheck;
  const frozen = base.governed_authorizations?.some(item => !item.consumed_by && !item.revoked);
  const failedConfirmation = !!command.error && !command.uncertain;
  const taskChanged = !!preview && (preview.expected_version !== base.version || preview.policy?.version !== policy?.version);
  const canPreview = !!policy && (choice === 'rule' ? !!policy.rule_ref : !!instanceId) && !frozen;
  const previewKey = JSON.stringify([base.id, base.version, base.current_revision.number, policy?.version, choice, choice === 'explicit' ? instanceId : null, previewCycle]);
  const available = preview?.status === 'selected' && !!preview.selection && preview.blockers.length === 0 && retryReady && !frozen && !taskChanged;
  function invalidate() { generation.current++; attemptedPreview.current = null; setReading(false); setPreview(null); setError(''); setPreviewCycle(value => value + 1); }
  async function readPreview(automatic = false) {
    if (!active || !connected || reading || command.locked || failedConfirmation || latest || editingPolicy || checking || revoking || !canPreview || automatic && attemptedPreview.current === previewKey) return;
    attemptedPreview.current = previewKey;
    const current = ++generation.current; setReading(true); setError(''); setPreview(null);
    try {
      const next = await apiRef.current.forProject(projectId).dispatchRulePreview(base.id, { revision: base.current_revision.number, ...(choice === 'explicit' ? { instance_id: instanceId } : {}) });
      if (generation.current === current) setPreview(next);
    } catch (error) { if (generation.current === current) { const next = asApiError(error); setError(next.message); onFailure(next); } }
    finally { if (generation.current === current) setReading(false); }
  }
  // One read per actual choice/revision/configuration return. A failed read waits for an explicit retry.
  useEffect(() => { void readPreview(true); }, [api, active, connected, previewKey, canPreview, reading, command.locked, failedConfirmation, latest, editingPolicy, checking, revoking]);
  async function readLatest() {
    let next = await apiRef.current.forProject(projectId).task(base.id);
    const last = next.runs.at(-1);
    if (last) { const checks = await apiRef.current.forProject(projectId).runSideEffectChecks(base.id, last.id); next = { ...next, runs: next.runs.map(run => run.id === last.id ? { ...run, side_effect_checks: checks.items } : run) }; }
    setLatest(next);
  }
  async function reviewLatest() { setReading(true); setError(''); try { await readLatest(); } catch (error) { const next = asApiError(error); setError(next.message); onFailure(next); } finally { setReading(false); } }
  function submit() {
    if (!active || !connected || reading || command.locked || failedConfirmation || latest || editingPolicy || !available || !preview?.selection || !reason.trim() || !base.execution_actions?.includes('dispatch')) return;
    const body = { command_id: newId('command'), expected_version: preview.expected_version, revision: base.current_revision.number, reason: reason.trim(), expected_selection: preview.selection, ...dispatchResourceWrite(resources), ...(previous && matchingCheck ? { side_effect_check_id: matchingCheck.check_id } : {}) };
    command.execute(() => apiRef.current.forProject(projectId).dispatchByRule(base.id, body), onSaved);
  }
  function savedGovernance(response: CommandResponse, kind: GovernanceSaveKind) { setBase(response.task); invalidate(); onGovernanceSaved(response, kind); }
  function closePolicy() { focusPolicyReturn.current = true; setEditingPolicy(false); }
  const locked = command.locked || reading;
  const sourceLocked = !connected || locked || failedConfirmation || !!latest || taskChanged || !!frozen;
  const explicitInstance = instances.find(item => item.instance_id === instanceId);
  async function refreshDirectory() { const directory = await apiRef.current.instances(projectId); setInstances(directory.items); setDirectoryError(''); }
  function configureSource(instance: AgentInstance, opener: HTMLElement) {
    if (!onConfigureSource || sourceLocked) return;
    sourceOpener.current = opener;
    onConfigureSource({ instance, onRefresh: refreshDirectory, onReturn: saved => { focusSourceReturn.current = true; invalidate(); if (saved) setInstances(current => current.map(item => item.instance_id === saved.instance_id ? saved : item)); setDirectoryGeneration(value => value + 1); } });
  }
  return <><div hidden={editingPolicy} inert={editingPolicy}><Modal active={active} title="预览并派发当前修订" className="execution-dialog" wide onClose={onClose} closeDisabled={command.locked || checking || revoking || editingPolicy}><form className="editor-form" onSubmit={event => { event.preventDefault(); submit(); }}><div className="modal-body">
    <p className="form-intro">{base.current_revision.requirements.goal} · 当前要求 r{base.current_revision.number}</p><details><summary>本次要求与完成标准</summary><RequirementView value={base.current_revision.requirements}/></details>
    {policyState && <RetryAllowance value={policyState}/>}
    <div className="execution-rule-actions execution-dispatch-settings"><button ref={policyOpener} type="button" className="button secondary" disabled={!connected || locked || failedConfirmation || !!latest || taskChanged || !!frozen} onClick={() => setEditingPolicy(true)}>执行设置</button></div>
    <fieldset className="form-fields" disabled={command.locked || !!latest || command.conflict}>
      <div className="execution-choice" role="group" aria-label="本次派发方式"><label><input type="radio" name={choiceId} value="rule" checked={choice === 'rule'} disabled={!policy?.rule_ref} onChange={() => { setChoice('rule'); invalidate(); }}/><span>按任务规则</span></label><label><input type="radio" name={choiceId} value="explicit" checked={choice === 'explicit'} onChange={() => { setChoice('explicit'); invalidate(); }}/><span>本次指定助手</span></label></div>
      {choice === 'rule' ? <p className="choice-help">使用已保存的规则 v{policy?.rule_ref?.version}。</p> : <><AgentCombobox label="本次协作助手" value={instanceId} onChange={value => { setInstanceId(value); invalidate(); }} disabled={command.locked || !!latest || command.conflict} options={[{ id: '', name: '请选择助手' }, ...(instanceId && !instances.some(item => item.instance_id === instanceId) ? [{ id: instanceId, name: '任务已保存的助手', detail: '助手信息尚未载入' }] : []), ...instances.map(item => ({ id: item.instance_id, name: item.label, runtime: item.runtime, detail: `${instanceRuntimeLabel(item)} · ${displayInstanceModel(item)}` }))]}/><p className="choice-help">只批准本次指定，不改任务规则与主控的自动派工范围。</p></>}
    </fieldset>
    {choice === 'explicit' && explicitInstance && onConfigureSource && <button type="button" className="button secondary small" disabled={sourceLocked} onClick={event => configureSource(explicitInstance, event.currentTarget)}>{sourceActionLabel(explicitInstance.runtime)}</button>}
    {directoryError && <ErrorNotice tone="warning" compact summary="助手列表没有载入，请重试。" detail={directoryError}><button type="button" className="text-button" disabled={!connected || locked} onClick={() => setDirectoryGeneration(value => value + 1)}>重新读取</button></ErrorNotice>}
    {previous && <section className="execution-section"><h3>重试前核对</h3><p>上次运行：{terminal ? TERMINAL_LABELS[terminal] : '尚未确认结束'}。</p>
      {check && <SideEffectCheckFacts check={check}/>}
      {!terminal ? <p className="notice warning">上次运行仍未确认结束，不能创建重试运行。</p> : <button type="button" className="button secondary" disabled={!connected || locked} onClick={() => setChecking(true)}>{check ? '重新核对上次运行影响' : '核对上次运行影响'}</button>}
      {terminal && !matchingCheck && <p className="choice-help">重试前需要上次运行的可重试核对记录。</p>}
      <p className="choice-help">人工批准会记入历史重试，不增加自动重试额度。</p>
    </section>}
    {frozen && <section className="execution-section"><p className="notice warning">本任务有未派发的授权，改派或重选前请先撤回。</p><button type="button" className="button secondary" disabled={!connected || locked} onClick={() => setRevoking(true)}>撤回未派发授权</button></section>}
    <section className="execution-section"><div className="dispatch-preview-heading"><h3>本次派发</h3><button ref={sourceFallback} type="button" className="button quiet small" disabled={!connected || locked || failedConfirmation || !!latest || !canPreview} onClick={() => void readPreview()}>{error ? '重试核对' : '重新核对'}</button></div>
      {reading && <p className="inline-loading" role="status">正在核对…</p>}
      {error && <ErrorNotice tone="error" role="alert" summary="核对没有完成，请重试。" detail={error}/>}
      {preview && <DispatchPreviewFacts value={preview} instances={instances} onConfigure={choice === 'rule' && onConfigureSource ? configureSource : undefined} configureDisabled={sourceLocked}/>}
      {preview && hasDispatchAccessBlocker(preview.blockers) && onReviewAccess && <div><button type="button" className="button secondary" disabled={sourceLocked} onClick={event => { sourceOpener.current = event.currentTarget; onReviewAccess(() => { focusSourceReturn.current = true; invalidate(); setDirectoryGeneration(value => value + 1); }); }}>授权与推进状态</button></div>}
    </section>
    <DispatchResources api={api} value={resources} onChange={changeResources} previousRouting={previous?.resource_routing ?? null} connected={connected} disabled={command.locked || !!latest || command.conflict || !!frozen}/>
    <label className="field">{previous ? '重试原因' : '派发说明'}<textarea required rows={2} value={reason} disabled={command.locked} onChange={event => { reasonEdited.current = true; setReason(event.target.value); }}/></label>
    <CommandNotice command={command} connected={connected || command.uncertain} onReview={readLatest}/><CommandAuthentication error={command.error}/>
    {taskChanged && <p className="notice warning">任务或策略版本已变化，请载入当前记录核对。</p>}
    {(taskChanged || failedConfirmation && !command.conflict) && !latest && <button type="button" className="button secondary" disabled={!connected || locked} onClick={() => void reviewLatest()}>载入最新状态并重新核对</button>}
    {latest && <section className="conflict-review panel sunken"><h3>当前任务 · r{latest.current_revision.number} · 版本 {latest.version}</h3><RequirementView value={latest.current_revision.requirements}/>{latest.execution_policy && <RetryAllowance value={latest.execution_policy}/>}<p>需重新预览，再批准派发。</p><button type="button" className="button secondary" onClick={() => { if (!base.runs.length && latest.runs.length && !reasonEdited.current) setReason(''); setBase(latest); if (!latest.execution_policy?.policy?.rule_ref) setChoice('explicit'); setLatest(null); invalidate(); command.clear(); }}>保留当前编辑</button></section>}
    {!base.execution_actions?.includes('dispatch') && <p className="notice warning">当前任务状态不允许新派发，请先查看验收或任务状态。</p>}
    </div><footer className="modal-footer"><button type="button" className="button secondary" disabled={command.locked} onClick={onClose}>返回</button><button className="button primary" disabled={!connected || locked || failedConfirmation || !!latest || !available || !reason.trim() || !base.execution_actions?.includes('dispatch')}>{command.busy ? '正在提交…' : '批准本次选择并派发'}</button></footer></form></Modal></div>
    {editingPolicy && <PolicyDialog api={api} projectId={projectId} task={base} connected={connected} onClose={closePolicy} onSaved={response => { if (!response.task.execution_policy?.policy?.rule_ref) setChoice('explicit'); closePolicy(); savedGovernance(response, 'policy'); }} onFailure={onFailure}/>}
    {checking && previous && <SideEffectDialog api={api.forProject(projectId)} task={base} runId={previous.id} instances={instances} connected={connected} onClose={() => setChecking(false)} onSaved={response => { setChecking(false); savedGovernance(response, 'side_effect_check'); }} onFailure={onFailure}/>}
    {revoking && <AuthorizationRevokeDialog api={api.forProject(projectId)} task={base} connected={connected} onClose={() => setRevoking(false)} onSaved={response => { setRevoking(false); savedGovernance(response, 'authorization_revoke'); }} onFailure={onFailure}/>}
  </>;
}

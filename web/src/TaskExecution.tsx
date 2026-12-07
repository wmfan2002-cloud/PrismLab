import { runName } from './chat/taskPresentation';
import { Settings2 } from 'lucide-react';
import { useEffect, useRef, useState, type FormEvent } from 'react';
import { ApiClient, asApiError, newId, type ApiError, type CommandResponse, type ExecutionAction, type TaskDetail } from './api';
import { Button, InlineLoading, Modal, RequirementView, TextButton } from './ui';
import RunRevisionFacts from './RunRevisionFacts';
import AgentSetup from './chat/AgentSetup';
import { AVAILABILITY, instanceName, instanceRuntimeLabel } from './chat/labels';
import { displayInstanceModel } from './chat/runtimeModel';
import AgentCombobox from './chat/AgentCombobox';
import CommandNotice from './chat/CommandNotice';
import CommandAuthentication from './chat/CommandAuthentication';
import { useCommand, useLatest } from './chat/useCommand';
import type { AgentInstance, NativeProfileState, ProjectSnapshot } from './chat/types';
import { DispatchConfigurationPreview } from './customization/TaskConfiguration';
import type { ExecutionPreview } from './customization/types';
import PolicyDialog from './execution/PolicyDialog';
import GovernedDispatchDialog, { type GovernanceSaveKind } from './execution/GovernedDispatchDialog';
import AuthorizationRevokeDialog from './execution/AuthorizationRevokeDialog';
import InstanceSourceDialog, { sourceActionLabel } from './chat/InstanceSourceDialog';
import type { DispatchResourceDraft, DispatchSourceRequest } from './execution/types';
import type { ConfigurationSettingsRequest } from './shell/useConfigurationReturn';
import { useLabWork } from './labActivity';
import DispatchAccessDialog from './execution/DispatchAccessDialog';
import TaskReviewDialog from './execution/TaskReviewDialog';
import { turnsExhausted } from './chat/usage';
import { initialDispatchReason } from './execution/dispatchDefaults';
import DispatchResources, { AUTOMATIC_RESOURCES, dispatchResourceWrite } from './resources/DispatchResources';
import { ErrorNotice } from './settings/ErrorNotice';

const ACTION_LABELS = { dispatch: '派发当前修订', review: '验收当前提交', deliver_revision: '发送新修订给当前协作助手' };
function revisionRecipients(task: TaskDetail) {
  return task.runs.filter(run => !run.exit && !run.withdrawal && !run.review_closed
    && (run.adopted_revisions.length ? Math.max(...run.adopted_revisions) : run.dispatched_revision) < task.current_revision.number
    && !run.pending_revision_authorizations?.includes(task.current_revision.number));
}

export default function TaskExecution({ api, projectId, task, instances = [], connected, onSaved, onGovernanceSaved, onFailure, actions, showGovernance = true, onConfigureChannels, onConfigurationSuspended, onPendingChange }: {
  api: ApiClient; projectId: string; task: TaskDetail; instances?: AgentInstance[]; connected: boolean; onSaved: (response: CommandResponse, action: ExecutionAction) => void; onFailure: (error: ApiError) => void;
  onGovernanceSaved?: (response: CommandResponse, kind: GovernanceSaveKind) => void;
  actions?: readonly ExecutionAction[]; showGovernance?: boolean;
  onConfigureChannels?: (request: ConfigurationSettingsRequest) => void;
  onConfigurationSuspended?: (suspended: boolean) => void;
  onPendingChange?: (pending: boolean) => void;
}) {
  const [action, setAction] = useState<ExecutionAction | null>(null);
  const resourceScope = JSON.stringify([projectId, api.conversationId, task.id]);
  const [resourceDraft, setResourceDraft] = useState<{ scope: string; value: DispatchResourceDraft } | null>(null);
  const resources = resourceDraft?.scope === resourceScope ? resourceDraft.value : AUTOMATIC_RESOURCES;
  function changeResources(value: DispatchResourceDraft) { setResourceDraft({ scope: resourceScope, value }); }
  const [settings, setSettings] = useState(false); const [revoking, setRevoking] = useState(false); const [updated, setUpdated] = useState<TaskDetail | null>(null);
  const [source, setSource] = useState<DispatchSourceRequest | null>(null);
  const [access, setAccess] = useState<{ onReturn: () => void } | null>(null);
  const reviewAccess = (onReturn: () => void) => setAccess({ onReturn });
  const [configurationSuspended, setConfigurationSuspended] = useState(false); const [configurationError, setConfigurationError] = useState<string>();
  const pending = !!action || settings || revoking || !!source || !!access || configurationSuspended;
  const pendingChange = useLatest(onPendingChange);
  useEffect(() => { pendingChange.current?.(pending); return () => pendingChange.current?.(false); }, [pending, pendingChange]);
  useLabWork('派发配置与说明', 'draft', configurationSuspended);
  function closeSource(saved?: AgentInstance) { source?.onReturn(saved); setSource(null); setConfigurationError(undefined); }
  function openChannels(request: ConfigurationSettingsRequest) {
    if (!onConfigureChannels) { request.onReturn('请从主工作台打开渠道设置。当前派发与来源配置已保留。'); return; }
    setConfigurationSuspended(true); onConfigurationSuspended?.(true);
    onConfigureChannels({ ...request, onReturn: error => { setConfigurationSuspended(false); onConfigurationSuspended?.(false); request.onReturn(error); } });
  }
  function configureChannels() {
    if (!source) return;
    setConfigurationError(undefined);
    openChannels({ label: source.instance.label, runtime: source.instance.runtime, onReturn: setConfigurationError });
  }
  const current = updated?.id === task.id && BigInt(updated.version) > BigInt(task.version) ? updated : task;
  const available = current.execution_actions?.filter(item => !actions || actions.includes(item));
  function governanceSaved(response: CommandResponse, kind: GovernanceSaveKind) { setUpdated(response.task); onGovernanceSaved?.(response, kind); }
  return <>{available?.includes('dispatch') && <Button variant={available.includes('review') ? 'secondary' : 'primary'} size="sm" disabled={!connected} onClick={() => setAction('dispatch')}>派发当前修订</Button>}
    {available?.includes('review') && <Button variant="primary" size="sm" disabled={!connected} onClick={() => setAction('review')}>验收当前提交</Button>}
    {available?.includes('deliver_revision') && <Button variant="secondary" size="sm" disabled={!connected} onClick={() => setAction('deliver_revision')}>{ACTION_LABELS.deliver_revision}</Button>}
    {showGovernance && current.execution_policy !== undefined && <Button variant="secondary" size="sm" icon={<Settings2 size={14}/>} disabled={!connected} onClick={() => setSettings(true)}>执行设置</Button>}
    {showGovernance && current.governed_authorizations?.some(item => !item.consumed_by && !item.revoked) && <Button variant="secondary" size="sm" className="execution-control" disabled={!connected} onClick={() => setRevoking(true)}>撤回未派发授权</Button>}
    {action === 'review' ? <TaskReviewDialog api={api} projectId={projectId} task={current} instances={instances} connected={connected} onClose={() => setAction(null)} onSaved={response => { setAction(null); onSaved(response, 'review'); }} onFailure={onFailure}/>
      : action === 'dispatch' && current.execution_policy?.policy ? <GovernedDispatchDialog active={!source && !access} onReviewAccess={reviewAccess} onConfigureSource={setSource} api={api} projectId={projectId} task={current} resourceDraft={resources} onResourceChange={changeResources} connected={connected} onClose={() => setAction(null)} onSaved={response => { setResourceDraft(null); setAction(null); onSaved(response, 'dispatch'); }} onGovernanceSaved={governanceSaved} onFailure={onFailure}/>
      : action && <ExecutionDialog active={!source && !access} onReviewAccess={reviewAccess} onConfigureSource={setSource} onConfigureChannels={openChannels} api={api} projectId={projectId} task={current} action={action} resourceDraft={resources} onResourceChange={changeResources} connected={connected} onClose={() => setAction(null)} onSaved={response => { if (action === 'dispatch') setResourceDraft(null); setAction(null); onSaved(response, action); }} onFailure={onFailure}/>}
    {access && <DispatchAccessDialog api={api} projectId={projectId} taskId={current.id} connected={connected} onClose={() => { access.onReturn(); setAccess(null); }} onFailure={onFailure}/>}
    {source && <InstanceSourceDialog active={!configurationSuspended} navigationError={configurationError} onManageChannels={configureChannels} api={api} projectId={projectId} instance={source.instance} connected={connected} onClose={() => closeSource()} onSaved={closeSource} onRefresh={source.onRefresh} onFailure={onFailure}/>}
    {settings && <PolicyDialog api={api} projectId={projectId} task={current} connected={connected} onClose={() => setSettings(false)} onSaved={response => { setSettings(false); governanceSaved(response, 'policy'); }} onFailure={onFailure}/>}
    {revoking && <AuthorizationRevokeDialog api={api.forProject(projectId)} task={current} connected={connected} onClose={() => setRevoking(false)} onSaved={response => { setRevoking(false); governanceSaved(response, 'authorization_revoke'); }} onFailure={onFailure}/>}
  </>;
}

function ExecutionDialog({ api, projectId, task, action, resourceDraft, onResourceChange, connected, onClose, onSaved, onFailure, active, onConfigureSource, onConfigureChannels, onReviewAccess }: {
  api: ApiClient; projectId: string; task: TaskDetail; action: Exclude<ExecutionAction, 'review'>; connected: boolean;
  onClose: () => void; onSaved: (response: CommandResponse) => void; onFailure: (error: ApiError) => void;
  active: boolean; onConfigureSource: (request: DispatchSourceRequest) => void;
  onConfigureChannels: (request: ConfigurationSettingsRequest) => void;
  onReviewAccess: (onReturn: () => void) => void;
  resourceDraft: DispatchResourceDraft; onResourceChange: (value: DispatchResourceDraft) => void;
}) {
  const apiRef = useLatest(api); const failure = useLatest(onFailure); const command = useCommand(onFailure);
  const [base, setBase] = useState(task); const [latest, setLatest] = useState<TaskDetail | null>(null);
  const [project, setProject] = useState<ProjectSnapshot | null>(null); const [instances, setInstances] = useState<AgentInstance[]>([]);
  const [instanceId, setInstanceId] = useState(task.customization?.default_instance_id ?? ''); const [profile, setProfile] = useState<NativeProfileState | null>(null);
  const [configuration, setConfiguration] = useState<ExecutionPreview | null>(null); const [configurationError, setConfigurationError] = useState('');
  const configurationGeneration = useRef(0);
  const [runId, setRunId] = useState('');
  const [reading, setReading] = useState(true); const [error, setError] = useState('');
  const [setup, setSetup] = useState(false);
  const [setupSuspended, setSetupSuspended] = useState(false); const [setupError, setSetupError] = useState<string>();
  const sourceOpener = useRef<HTMLButtonElement>(null); const focusSourceReturn = useRef(false);
  const accessOpener = useRef<HTMLButtonElement>(null); const focusAccessReturn = useRef(false);
  useEffect(() => { if (!active || reading && connected || !focusAccessReturn.current) return; const frame = requestAnimationFrame(() => { const opener = accessOpener.current; (opener?.disabled ? opener.closest<HTMLElement>('[role="dialog"]') : opener)?.focus(); focusAccessReturn.current = false; }); return () => cancelAnimationFrame(frame); }, [active, reading, connected]);
  useEffect(() => { if (!active || reading && connected || !focusSourceReturn.current) return; const frame = requestAnimationFrame(() => { const opener = sourceOpener.current; (opener?.disabled ? opener.closest<HTMLElement>('[role="dialog"]') : opener)?.focus(); focusSourceReturn.current = false; }); return () => cancelAnimationFrame(frame); }, [active, reading, connected]);
  const [reason, setReason] = useState(action === 'dispatch' ? initialDispatchReason(task) : '');
  const reasonEdited = useRef(false);
  const requirements = base.current_revision.requirements;
  async function readProject() {
    const [next, directory] = await Promise.all([apiRef.current.project(projectId), apiRef.current.instances(projectId)]);
    setProject(next); setInstances(directory.items);
  }
  async function retryRead() {
    setReading(true); setError('');
    try { await readProject(); }
    catch (error) { const next = asApiError(error); setError(next.message); onFailure(next); }
    finally { setReading(false); }
  }
  useEffect(() => {
    let active = true; setReading(true);
    Promise.all([api.project(projectId), api.instances(projectId)]).then(([next, directory]) => { if (active) { setProject(next); setInstances(directory.items); setError(''); } })
      .catch(error => { if (active) { const next = asApiError(error); setError(next.message); failure.current(next); } }).finally(() => { if (active) setReading(false); });
    return () => { active = false; };
  }, [api, projectId, failure]);
  useEffect(() => {
    let active = true; setProfile(null);
    if (instanceId) api.nativeProfile(projectId, instanceId).then(next => { if (active) { setProfile(next); setError(''); } }).catch(error => { if (active) { const next = asApiError(error); setError(next.message); failure.current(next); } });
    return () => { active = false; };
  }, [api, projectId, instanceId, instances, failure]);
  useEffect(() => {
    let live = true; const generation = ++configurationGeneration.current; setConfiguration(null); setConfigurationError('');
    if (!reading && active && action === 'dispatch' && base.customization && instanceId) api.forProject(projectId).executionPreview(base.id, instanceId, base.current_revision.number).then(next => { if (live && generation === configurationGeneration.current) setConfiguration(next); }).catch(error => { if (live && generation === configurationGeneration.current) { const next = asApiError(error); setConfigurationError(next.message); failure.current(next); } });
    return () => { live = false; configurationGeneration.current++; };
  }, [api, projectId, base.id, base.version, base.current_revision.number, !!base.customization, instanceId, action, failure, instances, reading, active]);
  const configurationConflict = command.error?.code === 'configuration_changed' || command.error?.code === 'configuration_confirmation_required';
  async function refreshConfiguration() {
    const generation = ++configurationGeneration.current;
    setConfiguration(null); setConfigurationError('');
    try { const next = await apiRef.current.forProject(projectId).executionPreview(base.id, instanceId, base.current_revision.number); if (generation !== configurationGeneration.current) return; setConfiguration(next); if (configurationConflict) command.clear(); }
    catch (error) { if (generation === configurationGeneration.current) { const next = asApiError(error); setConfigurationError(next.message); onFailure(next); } }
  }
  const recipients = revisionRecipients(base); const recipient = recipients.find(run => run.id === runId);
  const instance = instances.find(item => item.instance_id === instanceId);
  const dispatchBlock: { summary: string; detail?: string | null } | null = !project ? { summary: '正在读取项目授权…' } : project.status === 'paused' ? { summary: '项目已暂停，请先恢复项目推进。' }
    : !project.authorization.native_config || !project.authorization.model_calls ? { summary: '派发前需要项目的配置使用与模型调用授权。' }
    : turnsExhausted(project.authorization) ? { summary: '原生轮次预算已用完，请先调整项目授权。' }
    : !instanceId ? { summary: '选择本次协作助手。' }
    : !profile ? { summary: '正在读取实例能力…' } : !profile.configured ? { summary: '先为该协作助手登记原生配置来源。' }
    : !profile.capabilities[project.mode] ? { summary: '该实例不支持当前控制模式。', detail: profile.capabilities.reason }
    : instance?.availability !== 'available' ? { summary: '执行者当前不可启动。', detail: instance?.detail }
    : base.customization && configurationConflict ? { summary: '实例配置或项目模式已变化，请重新预览并核对后再派发。' }
    : base.customization && !configuration ? { summary: '正在读取本次派发的配置与依赖…', detail: configurationError }
    : base.customization && (!configuration?.available || !configuration.expected_configuration) ? { summary: '当前依赖或配置尚未满足派发条件。', detail: configuration?.blockers[0]?.message } : null;
  const dispatchBlocked = !!dispatchBlock;
  function submit(event: FormEvent) {
    event.preventDefault();
    if (!active || !connected || reading || command.locked || command.conflict || !reason.trim() || !base.execution_actions?.includes(action)) return;
    if (action === 'dispatch') {
      if (dispatchBlocked) return;
      const body = { command_id: newId('command'), expected_version: base.version, revision: base.current_revision.number, instance_id: instanceId, reason: reason.trim(), ...dispatchResourceWrite(resourceDraft), ...(base.customization && configuration?.expected_configuration ? { expected_configuration: configuration.expected_configuration } : {}) };
      command.execute(() => apiRef.current.forProject(projectId).dispatchTask(base.id, body), onSaved);
    } else {
      if (!recipient) return;
      const body = { command_id: newId('command'), expected_version: base.version, revision: base.current_revision.number, run_id: recipient.id, reason: reason.trim() };
      command.execute(() => apiRef.current.forProject(projectId).deliverRevision(base.id, body), onSaved);
    }
  }
  async function loadLatest() {
    setReading(true);
    try { setLatest(await apiRef.current.forProject(projectId).task(base.id)); setError(''); }
    catch (error) { const next = asApiError(error); setError(next.message); onFailure(next); }
    finally { setReading(false); }
  }
  const validAction = action === 'dispatch' ? !dispatchBlocked : !!recipient;
  function configureSource() {
    if (!instance || !connected || reading || command.locked || command.conflict || latest) return;
    onConfigureSource({ instance, onRefresh: readProject, onReturn: saved => { focusSourceReturn.current = true; setConfiguration(null); setProfile(null); if (saved) setInstances(current => current.map(item => item.instance_id === saved.instance_id ? saved : item)); void retryRead(); } });
  }
  return <><Modal active={active && !setupSuspended} title={ACTION_LABELS[action]} onClose={onClose} closeDisabled={command.locked || setup} wide><form className="editor-form" onSubmit={submit}><div className="modal-body">
    <p className="form-intro">{base.current_revision.requirements.goal} · 当前要求 r{base.current_revision.number}</p>
    {requirements && (action === 'dispatch' ? <details className="technical-details task-execution-requirements"><summary>本次要求与完成标准</summary><RequirementView value={requirements}/></details> : <RequirementView value={requirements}/>)}
    {reading && <InlineLoading>正在读取当前记录…</InlineLoading>}{error && <ErrorNotice role="alert" summary="项目与实例没有载入，请重试。" detail={error} action={<TextButton onClick={() => void retryRead()} disabled={!connected || reading || command.locked}>重新读取</TextButton>}/>}
    {action === 'dispatch' ? <><p className="choice-help">在同一任务中创建新的运行，旧运行与提交保留。批准后在现有项目授权内启动本次选择的 Agent。</p><AgentCombobox label="本次协作助手" value={instanceId} onChange={setInstanceId} disabled={command.locked || reading} options={[{ id: '', name: '请选择执行实例' }, ...instances.map(item => ({ id: item.instance_id, name: item.label, runtime: item.runtime, detail: `${instanceRuntimeLabel(item)} · ${displayInstanceModel(item)} · ${AVAILABILITY[item.availability]}`, unavailableReason: item.availability === 'available' ? undefined : item.detail ?? AVAILABILITY[item.availability] }))]}/>
      {instance && <button ref={sourceOpener} type="button" className="button secondary small" disabled={!connected || reading || command.locked || command.conflict || !!latest} onClick={configureSource}>{sourceActionLabel(instance.runtime)}</button>}
      {dispatchBlock && (dispatchBlock.detail ? <ErrorNotice tone="warning" role="status" summary={dispatchBlock.summary} detail={dispatchBlock.detail}/> : <p className="notice warning" role="status">{dispatchBlock.summary}</p>)}
      {base.customization && configuration && <DispatchConfigurationPreview value={configuration} instanceLabel={instance?.label}/>}
      {base.customization && instanceId && (configurationError || configurationConflict || configuration?.available === false) && <button type="button" className="button secondary small" disabled={command.locked} onClick={() => void refreshConfiguration()}>重新预览当前配置与依赖</button>}
      {project && <div className="task-actions"><button type="button" className="button secondary small" disabled={!connected || command.locked} onClick={() => setSetup(true)}>配置执行实例</button><button ref={accessOpener} type="button" className="button secondary small" disabled={!connected || reading || command.locked || command.conflict || !!latest} onClick={() => onReviewAccess(() => { focusAccessReturn.current = true; setConfiguration(null); void retryRead(); })}>授权与推进状态</button></div>}
      <DispatchResources api={api} value={resourceDraft} onChange={onResourceChange} previousRouting={base.runs.at(-1)?.resource_routing ?? null} connected={connected} disabled={command.locked || !!latest || command.conflict}/>
      <label className="field">{base.runs.length ? '重试原因' : '派发说明'}<textarea rows={2} required value={reason} disabled={command.locked} onChange={event => { reasonEdited.current = true; setReason(event.target.value); }}/></label>
    </> : <><p className="choice-help">把新修订发给同一运行；新要求排队到后续轮次送达，不停止正在执行的旧轮。</p>
      <label className="field">接收新修订的运行<select value={recipient ? runId : ''} onChange={event => setRunId(event.target.value)} disabled={command.locked || reading}><option value="">请选择运行</option>{recipients.map(run => <option key={run.id} value={run.id}>{runName(task.runs, run.id, instances)}</option>)}</select></label>
      {!recipients.length && <p className="notice warning">当前没有可接收此修订的运行。</p>}
      {recipient && <RunRevisionFacts run={recipient} instances={instances}/>}
      <label className="field">发送修订的原因<textarea rows={3} required value={reason} disabled={command.locked} onChange={event => setReason(event.target.value)}/></label>
    </>}
    <CommandNotice command={command} connected={connected || command.uncertain}/>
    <CommandAuthentication error={command.error}/>
    {command.conflict && !latest && <button type="button" className="text-button" onClick={() => void loadLatest()} disabled={!connected || reading}>载入最新版本</button>}
    {latest && <section className="conflict-review panel sunken"><h3>当前已保存要求 · r{latest.current_revision.number}</h3><RequirementView value={latest.current_revision.requirements}/><button type="button" className="button secondary" onClick={() => { if (action === 'dispatch' && !base.runs.length && latest.runs.length && !reasonEdited.current) setReason(''); setBase(latest); if (!revisionRecipients(latest).some(run => run.id === runId)) setRunId(''); setLatest(null); command.clear(); }}>保留当前编辑</button></section>}
    {!base.execution_actions?.includes(action) && <p className="notice warning">当前任务状态不再允许此操作，请关闭并查看任务。</p>}
    </div><footer className="modal-footer"><button type="button" className="button secondary" onClick={onClose} disabled={command.locked}>返回</button><button className="button primary" disabled={!connected || reading || command.locked || command.conflict || !reason.trim() || !base.execution_actions?.includes(action) || !validAction}>{command.busy ? '正在提交…' : action === 'dispatch' ? '批准并派发当前修订' : '授权并排队发送新修订'}</button></footer></form></Modal>
    {setup && project && <AgentSetup active={!setupSuspended} navigationError={setupError} onManageChannels={instance => { setSetupError(undefined); setSetupSuspended(true); onConfigureChannels({ label: instance.label, runtime: instance.runtime, onReturn: error => { setSetupSuspended(false); setSetupError(error); } }); }} api={api} project={project} instances={instances} connected={connected} onClose={() => setSetup(false)} onSaved={next => { setProject(next); setSetup(false); void readProject().catch(error => { const next = asApiError(error); setError(next.message); onFailure(next); }); }} onProgress={setProject} onRefresh={readProject} onFailure={onFailure}/>}
  </>;
}

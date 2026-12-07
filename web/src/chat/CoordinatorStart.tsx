import { useEffect, useMemo, useRef, useState, type FormEvent } from 'react';
import { ChevronDown } from 'lucide-react';
import { ApiClient, asApiError, newId, type ApiError } from '../api';
import { CHANNEL_SETTINGS, requestNavigationAfterClose } from '../shell/Navigation';
import { Modal, Notice, errorDetail } from '../ui';
import { AVAILABILITY, instanceRuntimeLabel, isNativeRuntime, runtimeLabel } from './labels';
import CommandAuthentication from './CommandAuthentication';
import CommandNotice from './CommandNotice';
import InstanceSourceDialog, { sourceActionLabel } from './InstanceSourceDialog';
import RuntimePicker, { selectable, useRuntimeOptions } from './RuntimePicker';
import ModelSelectionField from './ModelSelectionField';
import CoordinatorHandoff, { HandoffReadError, useCoordinatorSelection } from './CoordinatorHandoff';
import { useCommand, useLatest } from './useCommand';
import type { AgentInstance, NativeCapabilities, NativeProfileState, ProjectSnapshot } from './types';
import AgentCombobox from './AgentCombobox';
import { ExecutorChoices, type AgentChoiceOption, type ExecutorFilter } from './AgentChoice';
import { displayInstanceModel, effectiveInstanceModel, modelDefault, modelTerm, runtimeAllowsModel } from './runtimeModel';
import { useDefaultSource } from './defaultSource';
import { useInstanceProfiles } from './useInstanceProfiles';

type Mode = 'automatic' | 'fine' | '';
type PreparedMember = { instance: AgentInstance; profile: NativeProfileState };
type PreparedSelection = PreparedMember & { executors: PreparedMember[]; executorIds: string[]; mode: Mode; api: ApiClient; scope: string };

export default function CoordinatorStart({ api, project, instances, connected, onClose, onProgress, onRefresh, onFailure, initialInstanceId = '', initialRuntime = '', initialMode, createNew = false, active = true, onManageChannels, navigationError }: {
  api: ApiClient; project: ProjectSnapshot; instances: AgentInstance[]; connected: boolean;
  onClose: () => void; onProgress: (project: ProjectSnapshot) => void; onRefresh: () => Promise<void>; onFailure: (error: ApiError) => void;
  initialInstanceId?: string; initialRuntime?: string; initialMode?: Exclude<Mode, ''>; createNew?: boolean;
  active?: boolean; onManageChannels?: (instance: AgentInstance) => void; navigationError?: string;
}) {
  const apiRef = useLatest(api); const command = useCommand(onFailure); const composing = useRef(false);
  const scope = JSON.stringify([project.project_id, api.conversationId ?? project.conversation_id ?? 'default']);
  const [view, setView] = useState<'select' | 'profile'>('select');
  const matchedInitialInstance = !createNew && !initialInstanceId && initialRuntime
    ? instances.find(instance => instance.runtime === initialRuntime && instance.roles.includes('coordinator'))
    : undefined;
  const [creating, setCreating] = useState(createNew || (Boolean(initialRuntime) && !initialInstanceId && !matchedInitialInstance) || instances.length === 0);
  const [selected, setSelected] = useState(initialInstanceId || matchedInitialInstance?.instance_id || '');
  const [executors, setExecutors] = useState(project.executor_ids);
  const [executorFilter, setExecutorFilter] = useState<ExecutorFilter>({ query: '', selectedOnly: false });
  const [profileTarget, setProfileTarget] = useState<string | null>(null);
  const sourceOpener = useRef('coordinator');
  const [runtime, setRuntime] = useState(initialRuntime); const [label, setLabel] = useState('');
  const [modelDrafts, setModelDrafts] = useState<Record<string, string>>({});
  const [modes, setModes] = useState<Record<string, Mode>>({});
  const [savedInstances, setSavedInstances] = useState<AgentInstance[]>([]);
  const knownInstances = useMemo(() => {
    const known = new Map(instances.map(instance => [instance.instance_id, instance]));
    for (const saved of savedInstances) {
      const listed = known.get(saved.instance_id);
      if (!listed || BigInt(saved.version) > BigInt(listed.version)) known.set(saved.instance_id, saved);
    }
    return [...known.values()];
  }, [instances, savedInstances]);
  function remember(instance: AgentInstance) { setSavedInstances(current => [...current.filter(item => item.instance_id !== instance.instance_id), instance]); }
  const currentInstance = creating ? undefined : knownInstances.find(instance => instance.instance_id === selected);
  const runtimes = useRuntimeOptions(api, onFailure);
  const chosenRuntime = runtimes.options.find(option => option.runtime === (creating ? runtime : currentInstance?.runtime));
  const runtimeName = isNativeRuntime(runtime) ? runtimeLabel(runtime) : chosenRuntime?.display_name ?? runtime;
  const modelAllowed = runtimeAllowsModel(chosenRuntime); const model = modelDrafts[runtime] ?? '';
  const modelChoices = [...new Set(knownInstances.filter(item => item.runtime === runtime).flatMap(item => item.model ? [item.model] : []))];
  const hasNewDraft = !!runtime || !!label.trim() || Object.values(modelDrafts).some(value => !!value.trim());
  const profileKey = (instance: AgentInstance) => JSON.stringify([scope, instance.instance_id, instance.version, instance.availability]);
  const targetKey = currentInstance ? profileKey(currentInstance) : '';
  const [profileRead, setProfileRead] = useState<{ key: string; api: ApiClient; value: NativeProfileState } | null>(null);
  const profile = currentInstance && profileRead?.key === targetKey && profileRead.api === api ? profileRead.value : null;
  const [loading, setLoading] = useState(false); const [readError, setReadError] = useState('');
  const [preparationNote, setPreparationNote] = useState('');
  const [preparingLabel, setPreparingLabel] = useState('');
  const [prepared, setPrepared] = useState<PreparedSelection | null>(null);
  const readGeneration = useRef(0);
  const lifecycle = useRef(0);
  const commandEpoch = useRef(0);
  const form = useRef<HTMLFormElement>(null); const focusSource = useRef(false);
  const formBody = useRef<HTMLDivElement>(null); const sourceReading = useRef<{ body: number; list: number } | null>(null);
  const commandFeedback = useRef<HTMLDivElement>(null);
  const selection = useCoordinatorSelection({ api, project, connected, command, onSaved: next => { onProgress(next); onClose(); }, onFailure, onLeaveForRecovery: onClose });
  const busy = command.locked || selection.reading || !!prepared;
  const currentRuntime = creating ? runtime : currentInstance?.runtime ?? '';
  // The ordinary native source is DirectLocal, whose mode differs from Claude's general capability catalog.
  const capabilities: NativeCapabilities | undefined = profile?.configured ? profile.capabilities
    : isNativeRuntime(currentRuntime) ? { automatic: true, fine: false, summary_only: false, reason: null } : chosenRuntime?.modes;
  const modeKey = creating ? `new:${runtime}` : `existing:${selected}`;
  const mode: Mode = modes[modeKey] ?? initialMode ?? (capabilities?.[project.mode] ? project.mode : capabilities?.automatic ? 'automatic' : capabilities?.fine ? 'fine' : '');
  const executorKey = JSON.stringify([...executors].sort());
  const executorVersionKey = JSON.stringify([...executors].sort().map(id => { const instance = knownInstances.find(member => member.instance_id === id); return [id, instance?.version, instance?.availability]; }));
  const source = useLatest({ api, scope, active, connected, view, targetKey, mode, choiceKey: modeKey, executorKey, executorVersionKey });
  const unavailable = (instance: AgentInstance) => ['missing', 'unsupported'].includes(instance.availability);
  const entryUnavailable = !!currentInstance && (unavailable(currentInstance) || profile?.executable && ['missing', 'unsupported'].includes(profile.executable.availability));
  const targetAllowed = creating ? !!runtime && !!chosenRuntime && selectable(chosenRuntime, 'coordinator') : !!currentInstance?.roles.includes('coordinator');
  const executorReads = useInstanceProfiles(api, project.project_id, knownInstances.filter(instance => instance.instance_id !== currentInstance?.instance_id), active && connected && view === 'select', onFailure);
  const executorProfile = (id: string) => id === currentInstance?.instance_id ? profile : executorReads.profiles[id];
  const executorError = (id: string) => id === currentInstance?.instance_id ? readError : executorReads.errors[id];
  const executorPending = (id: string) => id === currentInstance?.instance_id ? loading : executorReads.pending.has(id);
  function executorCapabilities(instance: AgentInstance) {
    const saved = executorProfile(instance.instance_id);
    return saved?.configured ? saved.capabilities : isNativeRuntime(instance.runtime)
      ? { automatic: true, fine: false } : runtimes.options.find(option => option.runtime === instance.runtime)?.modes;
  }
  const selectedExecutors = executors.map(id => knownInstances.find(instance => instance.instance_id === id));
  const executorIssues = executors.flatMap((id, index) => {
    const instance = selectedExecutors[index];
    if (!instance) return [`${id} 已不在列表中，请取消选择。`];
    if (!instance.roles.includes('executor')) return [`${instance.label} 不能作为执行者，请取消选择。`];
    if (unavailable(instance)) return [`${instance.label} 需要先完成安装或修正启动配置。`];
    if (executorError(id)) return [`${instance.label} 的配置暂不可读，请重新读取。`];
    if (mode && !executorPending(id) && executorCapabilities(instance)?.[mode] === false) return [`${instance.label} 的当前配置不支持${mode === 'fine' ? '精细模式' : '自动模式'}，可调整模式或配置。`];
    return [];
  });
  const executorsLoading = executors.some(executorPending);
  const modeAllowed = !!mode && capabilities?.[mode] === true && !executorIssues.length && !executorsLoading;
  const executorOptions: AgentChoiceOption[] = knownInstances.map(instance => {
    const id = instance.instance_id; const saved = executorProfile(id); const chosen = executors.includes(id);
    const modeConflict = !!mode && saved?.configured && !saved.capabilities[mode];
    const resolvedModel = effectiveInstanceModel(instance);
    return { id, name: instance.label, runtime: instance.runtime, runtimeLabel: instanceRuntimeLabel(instance),
      detail: resolvedModel ? `${modelTerm(instance.runtime)} ${resolvedModel}` : modelDefault(instance.runtime),
      disabled: unavailable(instance), executorAllowed: instance.roles.includes('executor'), roleLabel: instance.roles.includes('executor') ? undefined : '仅主控',
      statusLabel: AVAILABILITY[instance.availability], unavailableReason: instance.availability === 'available' ? undefined : `${AVAILABILITY[instance.availability]}${instance.detail ? ` · ${instance.detail}` : ''}`,
      configurationLabel: chosen && modeConflict ? `不支持${mode === 'fine' ? '精细模式' : '自动模式'}` : chosen && saved && !saved.configured ? '开始时准备已有配置' : undefined,
      configurationWarning: !!modeConflict, configurationPending: chosen && executorPending(id), configurationError: chosen ? executorError(id) : undefined,
      configurationActionLabel: isNativeRuntime(instance.runtime) ? '配置来源' : '启动程序' };
  });
  const editingProfile = profileTarget ? knownInstances.find(instance => instance.instance_id === profileTarget) : currentInstance;
  const hasAdvancedIssue = executorIssues.length > 0 || (!!mode && capabilities?.[mode] !== true && !loading && !entryUnavailable);

  useEffect(() => { lifecycle.current++; return () => { lifecycle.current++; }; }, [api, scope, active, connected]);
  useEffect(() => { commandEpoch.current++; return () => { commandEpoch.current++; }; }, [scope, active]);

  async function readProfile(instance: AgentInstance) {
    const generation = ++readGeneration.current; const client = api; const key = profileKey(instance);
    const current = () => generation === readGeneration.current && client === source.current.api && source.current.scope === scope
      && source.current.connected && source.current.active && source.current.view === 'select' && source.current.targetKey === key;
    setLoading(true); setReadError('');
    try {
      const next = await client.nativeProfile(project.project_id, instance.instance_id);
      if (!current()) return false;
      setProfileRead({ key, api: client, value: next }); return true;
    } catch (failure) {
      if (current()) { setReadError(errorDetail(failure)); onFailure(asApiError(failure)); }
      return false;
    } finally { if (current()) setLoading(false); }
  }
  useEffect(() => {
    readGeneration.current++; setLoading(false); setReadError('');
    if (!active || !connected || view !== 'select' || !currentInstance) { setProfileRead(null); return; }
    if (!command.locked && (profileRead?.key !== targetKey || profileRead.api !== api)) void readProfile(currentInstance);
    return () => { readGeneration.current++; };
  }, [api, scope, active, connected, view, targetKey]);
  useEffect(() => { if (!active || !connected) setPrepared(null); }, [active, connected]);
  useEffect(() => {
    if (view === 'profile' && !editingProfile) { setProfileTarget(null); setView('select'); setPreparationNote('此助手已不在列表中，请重新选择。'); }
  }, [view, editingProfile]);
  useEffect(() => {
    if (!prepared || command.locked) return;
    setPrepared(null);
    if (!active || !connected || prepared.api !== api || prepared.scope !== scope || view !== 'select') return;
    if (!currentInstance || profileKey(prepared.instance) !== targetKey) { setPreparationNote('助手配置已更新，请核对后再开始。'); return; }
    if (!prepared.mode || !prepared.profile.capabilities[prepared.mode]) { setPreparationNote('当前配置不支持所选运行模式，请重新选择。'); return; }
    if (JSON.stringify([...prepared.executorIds].sort()) !== executorKey || prepared.executors.length !== prepared.executorIds.length || prepared.executors.some(member => {
      const current = knownInstances.find(instance => instance.instance_id === member.instance.instance_id);
      return !current || !current.roles.includes('executor') || profileKey(current) !== profileKey(member.instance) || !member.profile.configured || !member.profile.capabilities[prepared.mode as 'automatic' | 'fine'];
    })) { setPreparationNote('执行者配置已更新，请核对后再开始。'); return; }
    const epoch = commandEpoch.current; const key = targetKey; const memberKey = executorKey; const memberVersionKey = executorVersionKey;
    selection.prepare({ instance_id: prepared.instance.instance_id, executor_ids: prepared.executorIds, mode: prepared.mode }, { refresh: true,
      isCurrent: () => commandEpoch.current === epoch && source.current.scope === prepared.scope
        && source.current.active && source.current.connected && source.current.view === 'select' && source.current.targetKey === key && source.current.mode === prepared.mode && source.current.executorKey === memberKey && source.current.executorVersionKey === memberVersionKey,
    });
  }, [prepared, command.locked, active, connected, api, scope, view, targetKey, executorKey, knownInstances]);
  useEffect(() => { if (active && command.error) { commandFeedback.current?.focus(); commandFeedback.current?.scrollIntoView?.({ block: 'nearest' }); } }, [command.error, active]);
  useEffect(() => {
    if (!active || view !== 'select' || !focusSource.current) return;
    const frame = window.requestAnimationFrame(() => {
      if (formBody.current && sourceReading.current) formBody.current.scrollTop = sourceReading.current.body;
      const list = form.current?.querySelector('.team-choice-list'); if (list && sourceReading.current) list.scrollTop = sourceReading.current.list;
      const target = [...form.current?.querySelectorAll<HTMLElement>('[data-source-action]') ?? []].find(item => item.dataset.sourceAction === sourceOpener.current);
      const section = target?.closest('details'); if (section) section.open = true;
      target?.focus({ preventScroll: true }); focusSource.current = false;
    });
    return () => window.cancelAnimationFrame(frame);
  }, [active, view]);

  function clearNewDraft() { setRuntime(''); setLabel(''); setModelDrafts({}); }
  function changeChoice(next: () => void) { if (busy) return; command.clear(); setPreparationNote(''); setPreparingLabel(''); setPrepared(null); next(); }
  function backFromSource() { focusSource.current = true; setView('select'); setProfileTarget(null); setProfileRead(null); }
  function openExecutorSource(id: string) {
    if (!connected || busy) return;
    sourceOpener.current = `executor:${id}`;
    sourceReading.current = { body: formBody.current?.scrollTop ?? 0, list: form.current?.querySelector('.team-choice-list')?.scrollTop ?? 0 };
    setProfileTarget(id); setView('profile');
  }
  function begin(configureOnly = false) {
    if (!connected || busy || loading || command.conflict || !targetAllowed) return;
    if (!configureOnly && !entryUnavailable && !modeAllowed) return;
    const startedScope = scope; const requestedMode = mode; const epoch = commandEpoch.current;
    const current = () => commandEpoch.current === epoch && source.current.scope === startedScope;
    sourceOpener.current = 'coordinator';
    sourceReading.current = { body: formBody.current?.scrollTop ?? 0, list: form.current?.querySelector('.team-choice-list')?.scrollTop ?? 0 };
    if ((configureOnly || entryUnavailable) && currentInstance) { setPreparationNote(''); setProfileTarget(null); setView('profile'); return; }
    const executorIds = [...executors]; const requestedExecutors = selectedExecutors.filter((instance): instance is AgentInstance => !!instance);
    const id = creating ? newId('instance') : currentInstance!.instance_id;
    const body = { command_id: newId('command'), expected_version: '0', label: label.trim() || `${runtimeName} 主控`, runtime, model: modelAllowed ? model.trim() || null : null };
    const sourceCommands = new Map([id, ...executorIds].map(member => [member, newId('command')]));
    const sourcedMembers = new Map<string, AgentInstance>();
    let created = currentInstance;
    setPreparationNote(''); setPreparingLabel(currentInstance?.label ?? body.label); readGeneration.current++; setLoading(false);
    command.execute(async () => {
      if (!created) {
        created = await apiRef.current.saveInstance(project.project_id, id, body);
        if (current()) {
          remember(created); setSelected(created.instance_id); setCreating(false);
          setModes(current => ({ ...current, [`existing:${created!.instance_id}`]: requestedMode }));
          clearNewDraft(); void onRefresh().catch(() => undefined);
        }
      }
      if (configureOnly) return { instance: created, members: [] as PreparedMember[], client: apiRef.current };
      const candidates = [...new Map([created, ...requestedExecutors].map(instance => [instance.instance_id, instance])).values()];
      if (current()) {
        setPreparingLabel(candidates.length > 1 ? `${candidates[0].label} 等 ${candidates.length} 位助手` : candidates[0].label);
      }
      const members = await Promise.all(candidates.map(async candidate => {
        let sourced = sourcedMembers.get(candidate.instance_id);
        if (!sourced) {
          sourced = await useDefaultSource(apiRef.current, project.project_id, candidate, sourceCommands.get(candidate.instance_id)!);
          sourcedMembers.set(candidate.instance_id, sourced);
          if (current()) remember(sourced);
        }
        // A failed later read retries the same saved instances and source command identities.
        const savedProfile = await apiRef.current.nativeProfile(project.project_id, sourced.instance_id);
        return { instance: sourced, profile: savedProfile };
      }));
      return { instance: members.find(member => member.instance.instance_id === created!.instance_id)!.instance, members, client: apiRef.current };
    }, result => {
      if (!current()) return;
      setPreparingLabel('');
      remember(result.instance); setSelected(result.instance.instance_id); setCreating(false);
      void onRefresh().catch(() => undefined);
      if (!source.current.active || !source.current.connected || commandEpoch.current !== epoch || result.client !== apiRef.current) { setProfileRead(null); return; }
      if (configureOnly) { setProfileTarget(null); setView('profile'); return; }
      const next = result.members.find(member => member.instance.instance_id === result.instance.instance_id)!.profile;
      setProfileRead({ key: profileKey(result.instance), api: result.client, value: next });
      const needsSource = result.members.find(member => !member.profile.configured || unavailable(member.instance) || member.profile.executable && ['missing', 'unsupported'].includes(member.profile.executable.availability));
      if (needsSource) {
        const coordinatorSource = needsSource.instance.instance_id === result.instance.instance_id;
        sourceOpener.current = coordinatorSource ? 'coordinator' : `executor:${needsSource.instance.instance_id}`;
        setProfileTarget(coordinatorSource ? null : needsSource.instance.instance_id); setView('profile'); return;
      }
      const incompatible = result.members.find(member => !requestedMode || !member.profile.capabilities[requestedMode]);
      if (incompatible) { setPreparationNote(`${incompatible.instance.label} 的当前配置不支持所选运行模式，请调整模式或配置来源。`); executorReads.reload(executorIds); return; }
      setPrepared({ instance: result.instance, profile: next, executors: result.members.filter(member => executorIds.includes(member.instance.instance_id)), executorIds, mode: requestedMode, api: result.client, scope: startedScope });
    });
  }
  async function reviewCurrent() {
    const client = api; const epoch = lifecycle.current; const choiceKey = modeKey; const id = currentInstance?.instance_id;
    const current = () => lifecycle.current === epoch && source.current.api === client && source.current.scope === scope
      && source.current.active && source.current.connected && source.current.view === 'select' && source.current.choiceKey === choiceKey;
    await onRefresh();
    if (!current()) throw new Error('选择已变化');
    if (!id) return;
    const latest = (await client.instances(project.project_id)).items.find(instance => instance.instance_id === id);
    if (!latest) throw new Error('助手已被移除');
    const next = await client.nativeProfile(project.project_id, id);
    if (!current()) throw new Error('选择已变化');
    remember(latest); setProfileRead({ key: profileKey(latest), api: client, value: next }); setReadError('');
  }
  function submit(event: FormEvent) { event.preventDefault(); if (!composing.current && (modeAllowed || entryUnavailable)) begin(); }
  if (selection.preview) return <CoordinatorHandoff selection={selection} instances={knownInstances} command={command} connected={connected}/>;
  if (view === 'profile' && editingProfile) return <InstanceSourceDialog active={active} navigationError={navigationError} api={api} projectId={project.project_id} instance={editingProfile} connected={connected}
    onClose={backFromSource} onSaved={next => { remember(next); executorReads.reload([next.instance_id]); backFromSource(); void onRefresh().catch(() => undefined); }}
    onFailure={onFailure} onRefresh={onRefresh} onManageChannels={() => { if (onManageChannels) onManageChannels(editingProfile); else { onClose(); requestNavigationAfterClose(CHANNEL_SETTINGS); } }}/>;
  if (!active) return null;

  const showAdvanced = targetAllowed || creating || executorOptions.length > 0 || executors.length > 0;

  return <Modal title="开始对话" onClose={onClose} closeDisabled={busy} className="coordinator-start-modal coordinator-start-single">
    <form ref={form} className="editor-form" onSubmit={submit} onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }}>
      <div ref={formBody} className="modal-body">
        <fieldset className="coordinator-selection-fields" disabled={busy}>
          {!creating ? <>
            <AgentCombobox label="主控" value={selected} onChange={value => changeChoice(() => setSelected(value))} placeholder="选择主控"
              options={[{ id: '', name: '选择主控' }, ...knownInstances.filter(instance => instance.roles.includes('coordinator')).map(instance => ({
                id: instance.instance_id, name: instance.label, runtime: instance.runtime,
                detail: `${instanceRuntimeLabel(instance)} · ${displayInstanceModel(instance)}`,
                unavailableReason: instance.availability === 'available' ? undefined : `${AVAILABILITY[instance.availability]}${unavailable(instance) ? ' · 可继续配置' : ''}`,
              }))]}/>
            <button type="button" className="text-button coordinator-add" onClick={() => changeChoice(() => setCreating(true))}>{hasNewDraft ? '继续填写新助手' : '添加新的助手'}</button>
          </> : <>
            <RuntimePicker api={api} connected={connected} label="Agent" role="coordinator" options={runtimes.options} value={runtime} onChange={value => changeChoice(() => setRuntime(value))} error={runtimes.error} loading={runtimes.loading} onReload={() => void runtimes.reload()}/>
            {knownInstances.length > 0 && <button type="button" className="text-button justify-self-start" onClick={() => changeChoice(() => setCreating(false))}>使用已有助手</button>}
          </>}

          {entryUnavailable && <div className="notice warning" role="status"><p>{profile?.executable?.detail ?? currentInstance?.detail ?? '尚未检测到可用程序，可以继续查看安装与配置。'}</p></div>}
          {readError && <Notice tone="error" role="alert" detail={readError} action={<button type="button" className="text-button" disabled={!connected || loading} onClick={() => currentInstance && void readProfile(currentInstance)}>重新读取配置</button>}>配置读取失败，请重试。</Notice>}

          {targetAllowed && <section className="grid gap-2">
            <label className="field mode-choice">运行模式
              <select value={mode} onChange={event => { setModes(current => ({ ...current, [modeKey]: event.target.value as Mode })); setPreparationNote(''); }} disabled={loading}>
                <option value="">请选择运行模式</option>
                <option value="automatic" disabled={!capabilities?.automatic}>自动 · 授权范围内自主推进</option>
                <option value="fine" disabled={!capabilities?.fine}>精细 · 执行前逐项确认</option>
              </select>
            </label>
            {mode === 'automatic' && <p className="choice-help">自动模式在授权范围内自主推进，可随时暂停或停止。</p>}
            {mode === 'fine' && <p className="choice-help">精细模式在关键操作执行前逐项确认。</p>}
            {!!mode && capabilities?.[mode] !== true && !loading && !entryUnavailable && <p className="choice-help">{capabilities?.reason ?? '当前配置不支持所选模式，请调整模式或配置来源。'}</p>}
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="coordinator-source-state" role="status">{loading ? '正在读取配置…' : profile?.configured ? '使用已保存配置' : isNativeRuntime(currentRuntime) ? '默认沿用本机配置' : '默认使用已发现程序'}</span>
              <button type="button" className="text-button" data-source-action="coordinator" onClick={() => begin(true)} disabled={!connected || loading || command.conflict}>{currentRuntime && !isNativeRuntime(currentRuntime) ? sourceActionLabel(currentRuntime) : '调整配置来源'}</button>
            </div>
            {profile?.capabilities.reason && <p className="choice-help">{profile.capabilities.reason}</p>}
          </section>}

          {showAdvanced && (creating || executorOptions.length > 0 || executors.length > 0) && <details className="start-advanced runtime-details border-t border-border/60 pt-2" open={hasAdvancedIssue ? true : undefined}>
            <summary>
              <span>高级选项（模型与团队）</span>
              <ChevronDown size={14} aria-hidden/>
            </summary>
            <div className="grid gap-3 pt-2">
              {creating && chosenRuntime && <section className="coordinator-model-choice"><ModelSelectionField api={api} projectId={project.project_id} connected={connected} runtime={runtime} label={modelTerm(runtime)} value={model}
                onChange={value => setModelDrafts(current => ({ ...current, [runtime]: value }))} choices={modelChoices} modelAllowed={modelAllowed} modelResume={chosenRuntime.model_resume} disabled={busy || !connected}/></section>}
              {creating && <label className="field">助手名称 <span className="field-hint">可留空</span><input value={label} onChange={event => setLabel(event.target.value)} maxLength={200} placeholder={runtimeName ? `${runtimeName} 主控` : '主控'}/></label>}

              {(executorOptions.length > 0 || executors.length > 0) && <section className="coordinator-start-team" aria-label="本次执行者">
                <ExecutorChoices options={executorOptions} selected={executors} onChange={ids => changeChoice(() => setExecutors(ids))} disabled={busy}
                  onConfigure={openExecutorSource} configurationDisabled={!connected || busy} onReloadConfiguration={id => { if (currentInstance && id === currentInstance.instance_id) void readProfile(currentInstance); else executorReads.reload([id]); }}
                  filter={{ value: executorFilter, onChange: setExecutorFilter }}/>
                {executorIssues.length > 0 && <div className="start-team-issues" role="status">{executorIssues.map(issue => <p key={issue}>{issue}</p>)}</div>}
              </section>}
            </div>
          </details>}
        </fieldset>
        {command.busy && preparingLabel && <p className="choice-help" role="status">正在准备 {preparingLabel}…</p>}
        {preparationNote && <p className="notice warning" role="status">{preparationNote}</p>}
        {command.error && <div ref={commandFeedback} tabIndex={-1} aria-label="操作结果">{preparingLabel && <p className="choice-help">{preparingLabel} 的配置尚未完成。</p>}<CommandNotice command={command} connected={connected || command.uncertain} onReview={reviewCurrent}/><CommandAuthentication error={command.error}/></div>}
        <HandoffReadError text={selection.readError}/>
      </div>
      <footer className="modal-footer coordinator-start-footer"><button type="button" className="button secondary" onClick={onClose} disabled={busy}>取消</button>
        <button className="button primary" disabled={!connected || busy || loading || command.conflict || !targetAllowed || (!modeAllowed && !entryUnavailable)}>{selection.reading ? '正在准备对话…' : command.busy || prepared ? '正在准备配置…' : entryUnavailable ? '查看安装与配置' : '开始对话'}</button>
      </footer>
    </form>
  </Modal>;
}

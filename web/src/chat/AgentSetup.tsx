import { useEffect, useMemo, useRef, useState, type FormEvent, type ReactNode } from 'react';
import { CheckCircle2, ChevronDown, Info, NotebookPen, Plus, RefreshCw, Settings2 } from 'lucide-react';
import { ApiClient, asApiError, newId, type ApiError } from '../api';
import { CHANNEL_SETTINGS, requestNavigationAfterClose } from '../shell/Navigation';
import { Button, IconButton, Notice, TextButton } from '../ui';
import { ContextSurface } from '../ui/ContextSurface';
import { useContextDraft, useContextDraftWork } from './useContextDraft';
import { sameDraftValue } from '../drafts/store';
import { CoordinatorChoice, type AgentChoiceOption, type ExecutorFilter } from './AgentChoice';
import AgentAvatar from './AgentAvatar';
import ModelBrandIcon from './ModelBrandIcon';
import CoordinatorBadge from './CoordinatorBadge';
import CommandNotice from './CommandNotice';
import CommandAuthentication from './CommandAuthentication';
import { useCommand, useLatest } from './useCommand';
import type { AgentInstance, ProjectSnapshot } from './types';
import InstanceSourceDialog, { sourceActionLabel } from './InstanceSourceDialog';
import { rosterEdit, sameMembers, useCoordinatorSelection } from './CoordinatorHandoff';
import RuntimePicker, { selectable, useRuntimeOptions } from './RuntimePicker';
import ModelSelectionField from './ModelSelectionField';
import TeamModelEditor from './TeamModelEditor';
import InstanceInstructionsEditor from './InstanceInstructionsEditor';
import { AVAILABILITY, instanceRuntimeLabel, isNativeRuntime } from './labels';
import { ReportedBudgetFields, ReportedBudgetSummary, reportedBudgetReason, validReportedLimits } from './ReportedBudget';
import { displayInstanceModel, effectiveInstanceModel, modelTerm, runtimeAllowsModel } from './runtimeModel';
import { turnUsage } from './usage';
import ServiceConcurrencySettings from './ServiceConcurrencySettings';
import { useDefaultSource } from './defaultSource';
import { useInstanceProfiles } from './useInstanceProfiles';
import { rebaseExecutorDraft, teamJoinOperation } from './teamJoin';
import UsagePricingSettings from '../pricing/UsagePricingSettings';
import TechnicalDetails from './TechnicalDetails';
import type { AgentConfigApi } from '../settings/api';
import RuleEnforcementSettings from '../execution/RuleEnforcementSettings';
import { useNativeMcpMode } from '../resources/useNativeMcpMode';
import { TeamSchedulingControls } from './TeamAutomatic';

type TeamReading = { body: number; list: number; filter: string };

export default function AgentSetup({ api, project: observedProject, instances: listedInstances, connected, onClose, onSaved, onProgress, onRefresh, onFailure, active = true, onManageChannels, onChooseModel, navigationError, embedded = false, autoTeamActive = false, showScheduling = false, sectionRequest, onPendingChange }: {
  api: ApiClient; project: ProjectSnapshot; instances: AgentInstance[]; connected: boolean;
  active?: boolean; onManageChannels?: (instance: AgentInstance) => void; navigationError?: string;
  onClose: () => void; onSaved: (project: ProjectSnapshot) => void; onProgress?: (project: ProjectSnapshot) => void; onRefresh: () => Promise<void>; onFailure: (error: ApiError) => void;
  embedded?: boolean; autoTeamActive?: boolean; showScheduling?: boolean; sectionRequest?: { id: number; section: 'team' | 'mode' }; onPendingChange?: (pending: boolean) => void;
  onChooseModel?: (instance: AgentInstance) => void;
}) {
  const command = useCommand(onFailure);
  const [ruleLocked, setRuleLocked] = useState(false);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const apiRef = useLatest(api);
  const mcp = useNativeMcpMode(api, connected);
  const [savedProject, setSavedProject] = useState<ProjectSnapshot | null>(null);
  const project = savedProject && savedProject.project_id === observedProject.project_id && savedProject.conversation_id === observedProject.conversation_id && BigInt(savedProject.version) > BigInt(observedProject.version) ? savedProject : observedProject;
  const scope = JSON.stringify([project.project_id, project.conversation_id ?? 'default']);
  const projectRef = useLatest(project);
  const [draftBaseline, setDraftBaseline] = useContextDraft(scope, 'team-base', () => ({ coordinator: project.coordinator?.instance_id ?? '', executors: project.executor_ids, mode: project.mode }), embedded);
  const [savedInstances, setSavedInstances] = useState<AgentInstance[]>([]);
  // A successful response is usable even when the parent's next directory read is delayed or fails.
  const instances = useMemo(() => {
    const known = new Map(listedInstances.map(instance => [instance.instance_id, instance]));
    for (const saved of savedInstances) {
      const listed = known.get(saved.instance_id);
      if (!listed || BigInt(saved.version) > BigInt(listed.version)) known.set(saved.instance_id, saved);
    }
    return [...known.values()];
  }, [listedInstances, savedInstances]);
  useEffect(() => {
    setSavedInstances(current => {
      const pending = current.filter(saved => !listedInstances.some(listed => listed.instance_id === saved.instance_id && BigInt(listed.version) >= BigInt(saved.version)));
      return pending.length === current.length ? current : pending;
    });
  }, [listedInstances]);
  function rememberInstance(instance: AgentInstance) { setSavedInstances(current => [...current.filter(item => item.instance_id !== instance.instance_id), instance]); }
  const selection = useCoordinatorSelection({ api, project, connected, command, onSaved: next => { adoptProject(next); onSaved(next); }, onFailure, onLeaveForRecovery: onClose });
  const [coordinator, setCoordinator] = useContextDraft(scope, 'team-coordinator', () => project.coordinator?.instance_id ?? '', embedded);
  const [executors, setExecutors] = useContextDraft(scope, 'team-executors', () => project.executor_ids, embedded);
  const [executorFilter, setExecutorFilter] = useContextDraft<ExecutorFilter>(scope, 'team-filter', () => ({ query: '', selectedOnly: false }), embedded);
  const teamRoot = useRef<HTMLFormElement>(null); const teamBody = useRef<HTMLDivElement>(null);
  const sourceOpener = useRef<{ node: HTMLElement; key: string | null } | null>(null); const sourceReading = useRef<TeamReading | null>(null); const focusSource = useRef(false);
  const [mode, setMode] = useContextDraft(scope, 'team-mode', () => project.mode, embedded);
  const [removedConflict, setRemovedConflict] = useState<{ id: string; label: string } | null>(null);
  const modeResolution = useRef<HTMLParagraphElement>(null);
  const [adding, setAdding] = useContextDraft(scope, 'team-adding', () => instances.length === 0, embedded);
  const [label, setLabel] = useContextDraft(scope, 'team-label', () => '', embedded);
  const [newInstructions, setNewInstructions] = useContextDraft(scope, 'team-new-instructions', () => '', embedded);
  // No preselected (or remembered) runtime: each new instance names its runtime from the loaded catalog.
  const [runtime, setRuntime] = useContextDraft(scope, 'team-runtime', () => '', embedded);
  const runtimes = useRuntimeOptions(api, onFailure);
  const chosenRuntime = runtimes.options.find(option => option.runtime === runtime);
  const modelAllowed = runtimeAllowsModel(chosenRuntime, true);
  /** Instance models can use arguments or session configuration; an existing override can still be cleared. */
  const modelEditable = (instance: AgentInstance) => !!instance.model || runtimeAllowsModel(runtimes.options.find(option => option.runtime === instance.runtime), isNativeRuntime(instance.runtime));
  const [modelDrafts, setModelDrafts] = useContextDraft<Record<string, string>>(scope, 'team-models', () => ({}), embedded);
  const model = modelDrafts[runtime] ?? '';
  const modelChoices = instances.filter(item => item.runtime === runtime).flatMap(item => item.model ? [item.model] : []);
  const hasNewDraft = !!label.trim() || !!runtime || !!newInstructions.trim() || Object.values(modelDrafts).some(value => !!value.trim());
  const [addedId, setAddedId] = useContextDraft<string | null>(scope, 'team-added', () => null, embedded); const added = instances.find(item => item.instance_id === addedId);
  const [joinTarget, setJoinTarget] = useContextDraft<string | null>(scope, 'team-join', () => null, embedded); const [additionStep, setAdditionStep] = useState('');
  const [savedMessage, setSavedMessage] = useState('');
  const addedPanel = useRef<HTMLElement>(null); const focusAdded = useRef(false); const composing = useRef(false);
  const instanceRef = useLatest(instances);
  const profileReads = useInstanceProfiles(api, project.project_id, instances, active && connected, onFailure);
  const { profiles } = profileReads;
  const [profileTarget, setProfileTarget] = useState<string | null>(null);
  const [modelBase, setModelBase] = useContextDraft<AgentInstance | null>(scope, 'team-model-base', () => null, embedded); const modelTarget = modelBase?.instance_id ?? null;
  const [editedModel, setEditedModel] = useContextDraft(scope, 'team-model-edit', () => '', embedded);
  const modelOpener = useRef<{ node: HTMLElement; key: string | null } | null>(null); const modelReading = useRef<TeamReading | null>(null);
  const modelCurrent = instances.find(instance => instance.instance_id === modelTarget);
  const [instructionsBase, setInstructionsBase] = useContextDraft<AgentInstance | null>(scope, 'team-instructions-base', () => null, embedded);
  const [editedInstructions, setEditedInstructions] = useContextDraft(scope, 'team-instructions-edit', () => '', embedded);
  const instructionsCurrent = instances.find(instance => instance.instance_id === instructionsBase?.instance_id);
  const filterRef = useLatest(executorFilter);
  function reading(): TeamReading { return { body: teamBody.current?.scrollTop ?? 0, list: teamRoot.current?.querySelector('.team-choice-list')?.scrollTop ?? 0, filter: JSON.stringify(filterRef.current) }; }
  function restoreReading(position: TeamReading | null) {
    if (!position || position.filter !== JSON.stringify(filterRef.current)) return;
    if (teamBody.current) teamBody.current.scrollTop = position.body;
    const list = teamRoot.current?.querySelector('.team-choice-list'); if (list) list.scrollTop = position.list;
  }
  useEffect(() => {
    if (!active || profileTarget || !focusAdded.current && !focusSource.current) return;
    const frame = window.requestAnimationFrame(() => {
      if (focusAdded.current) addedPanel.current?.focus();
      else {
        const opener = sourceOpener.current;
        const restored = opener?.node.isConnected && opener.node.getAttribute('data-source-action') === opener.key ? opener.node : [...teamRoot.current?.querySelectorAll<HTMLButtonElement>('button[data-source-action]') ?? []].find(button => button.dataset.sourceAction === opener?.key);
        const conflictId = opener?.key?.startsWith('conflict:') ? opener.key.slice('conflict:'.length) : null;
        const resolved = conflictId ? [...teamRoot.current?.querySelectorAll<HTMLButtonElement>('button[data-source-action]') ?? []].find(button => button.dataset.sourceAction === `coordinator:${conflictId}` || button.dataset.sourceAction === `executor:${conflictId}`) : undefined;
        restoreReading(sourceReading.current);
        (restored ?? resolved ?? teamRoot.current?.querySelector<HTMLElement>('.executor-search input') ?? teamRoot.current?.querySelector<HTMLElement>('[role="combobox"]'))?.focus({ preventScroll: true });
      }
      focusAdded.current = false; focusSource.current = false;
    });
    return () => window.cancelAnimationFrame(frame);
  }, [active, profileTarget, addedId]);
  const participating = [...new Set([coordinator, ...executors].filter(Boolean))];
  const profilesPending = participating.some(id => profileReads.pending.has(id));
  const failedProfiles = participating.filter(id => profileReads.errors[id]);
  const checkedProfiles = !profilesPending && failedProfiles.length === 0;
  const unconfigured = participating.filter(id => profiles[id] && !profiles[id].configured);
  const configurationIssues = [...failedProfiles, ...unconfigured];
  const modeAllowed = participating.every(id => profiles[id]?.configured && profiles[id]?.capabilities[mode] === true);
  const modeLabel = mode === 'fine' ? '精细模式' : '自动模式';
  const alternativeMode = mode === 'fine' ? 'automatic' : 'fine';
  const alternativeAllowed = checkedProfiles && participating.every(id => profiles[id]?.configured && profiles[id]?.capabilities[alternativeMode] === true);
  const conflictsWithMode = (id: string) => !profileReads.pending.has(id) && !profileReads.errors[id] && profiles[id]?.configured === true && profiles[id]?.capabilities[mode] === false;
  const modeConflicts = participating.filter(conflictsWithMode);
  const chosenCapabilities = coordinator ? profiles[coordinator]?.capabilities : undefined;
  const choices: AgentChoiceOption[] = instances.map(instance => {
    const resolvedModel = effectiveInstanceModel(instance);
    return { id: instance.instance_id, name: instance.label, runtime: instance.runtime, runtimeLabel: instanceRuntimeLabel(instance), model: resolvedModel,
      detail: resolvedModel ? `${modelTerm(instance.runtime)} ${resolvedModel}` : undefined, disabled: instance.availability === 'missing' || instance.availability === 'unsupported',
      statusLabel: AVAILABILITY[instance.availability], unavailableReason: instance.availability === 'available' ? undefined : `${AVAILABILITY[instance.availability]}${instance.detail ? ` · ${instance.detail}` : ''}`,
      executorAllowed: instance.roles.includes('executor'), roleLabel: !instance.roles.includes('executor') ? instance.roles.includes('coordinator') ? '仅主控' : '当前不可参与协作' : !instance.roles.includes('coordinator') ? '仅执行者' : undefined,
      modelActionLabel: `修改${modelTerm(instance.runtime)}`, modelUnavailableReason: modelEditable(instance) ? undefined : (resolvedModel ? `固定使用 ${resolvedModel}` : '沿用本机默认模型'),
      configurationLabel: conflictsWithMode(instance.instance_id) ? `不支持${modeLabel}` : profiles[instance.instance_id]?.configured ? undefined : profiles[instance.instance_id] ? '需要配置' : '配置待确认', configurationWarning: conflictsWithMode(instance.instance_id), configurationPending: profileReads.pending.has(instance.instance_id), configurationError: profileReads.errors[instance.instance_id],
      configurationActionLabel: isNativeRuntime(instance.runtime) ? '配置来源' : '启动程序' };
  });
  const canChoose = project.available_actions.includes('select_coordinator');
  // Executors stay editable while the same coordinator keeps unfinished tasks, questions or approvals.
  const canEditRoster = canChoose || project.available_actions.includes('edit_executors');
  const modeLockReason = canChoose ? undefined : project.coordinator_lock_reason ?? '暂不能更换主控或模式。';
  const rosterLockReason = canEditRoster ? undefined : project.roster_lock_reason ?? project.coordinator_lock_reason ?? '暂不能调整团队。';
  const conflictActionsDisabled = !connected || command.locked || command.conflict || selection.reading || ruleLocked;
  const changingCoordinator = (coordinator || null) !== (project.coordinator?.instance_id ?? null);
  const teamDirty = changingCoordinator || mode !== project.mode || !sameMembers(executors, project.executor_ids);
  useContextDraftWork(scope, 'team', `${project.conversation_name ?? project.name} · 团队设置`, teamDirty || hasNewDraft || !!modelTarget || !!instructionsBase, embedded);
  const pending = command.locked || selection.reading || !!selection.preview || !!profileTarget || ruleLocked;
  useEffect(() => { onPendingChange?.(pending); return () => onPendingChange?.(false); }, [pending, onPendingChange]);
  useEffect(() => {
    const next = { coordinator: project.coordinator?.instance_id ?? '', executors: project.executor_ids, mode: project.mode };
    if (sameDraftValue(draftBaseline, next)) return;
    setExecutors(current => rebaseExecutorDraft(current, draftBaseline.executors, next.executors));
    setCoordinator(current => current === draftBaseline.coordinator ? next.coordinator : current);
    setMode(current => current === draftBaseline.mode ? next.mode : current); setDraftBaseline(next);
  }, [project.coordinator?.instance_id, project.executor_ids, project.mode, draftBaseline, setCoordinator, setExecutors, setMode, setDraftBaseline]);
  useEffect(() => {
    if (!active || !sectionRequest) return;
    const frame = window.requestAnimationFrame(() => {
      const target = teamRoot.current?.querySelector<HTMLElement>(sectionRequest.section === 'mode' ? '.mode-choice button, .mode-choice select' : '.executor-search input');
      target?.scrollIntoView?.({ block: 'nearest' }); target?.focus({ preventScroll: true });
    });
    return () => window.cancelAnimationFrame(frame);
  }, [active, sectionRequest?.id]);
  const canSave = canChoose || changingCoordinator || (canEditRoster && rosterEdit(project, { instance_id: coordinator || null, executor_ids: executors, mode }));
  function save(event: FormEvent) {
    event.preventDefault(); if (composing.current || !connected || command.locked || command.conflict || !canSave || !modeAllowed || selection.reading || ruleLocked || modelTarget || instructionsBase || hasNewDraft) return;
    setAdditionStep(''); setSavedMessage('');
    selection.prepare({ instance_id: coordinator || null, executor_ids: [...executors], mode });
  }
  function resetTeam() {
    if (command.locked || selection.reading || ruleLocked) return;
    const current = projectRef.current;
    setCoordinator(current.coordinator?.instance_id ?? ''); setExecutors(current.executor_ids); setMode(current.mode);
    setDraftBaseline({ coordinator: current.coordinator?.instance_id ?? '', executors: current.executor_ids, mode: current.mode });
    command.clear();
  }
  function add(selectForTeam = false) {
    if (!connected || command.locked || command.conflict || selection.reading || ruleLocked || !chosenRuntime || !selectable(chosenRuntime) || selectForTeam && (!canEditRoster || !chosenRuntime.roles.includes('executor'))) return;
    const id = newId('instance'); const body = { command_id: newId('command'), expected_version: '0', label: label.trim() || chosenRuntime.display_name, runtime, model: modelAllowed ? model.trim() || null : null, instructions: newInstructions.trim() || null };
    const sourceCommand = newId('command');
    let created: AgentInstance | undefined;
    let join: ReturnType<typeof teamJoinOperation> | undefined;
    setJoinTarget(selectForTeam ? id : null); setSavedMessage(''); setAdditionStep('正在保存助手…');
    command.execute(async () => {
      if (!created) {
        created = await apiRef.current.saveInstance(project.project_id, id, body);
        rememberInstance(created); setAddedId(created.instance_id); focusAdded.current = true;
        discardNewDraft(); void onRefresh().catch(() => undefined);
      }
      if (selectForTeam) {
        join ??= teamJoinOperation({ client: () => apiRef.current, projectId: project.project_id, instance: created,
          onInstance: rememberInstance, onProject: adoptProject, onStep: setAdditionStep });
        return join();
      }
      setAdditionStep('正在准备助手配置…');
      return { instance: await useDefaultSource(apiRef.current, project.project_id, created, sourceCommand), project: null };
    }, result => {
      rememberInstance(result.instance); setAddedId(result.instance.instance_id); setAdditionStep('');
      if (result.project) { adoptProject(result.project); setJoinTarget(null); }
      void onRefresh().catch(() => undefined);
    });
  }
  function adoptProject(next: ProjectSnapshot) {
    const current = projectRef.current;
    const latest = BigInt(current.version) > BigInt(next.version) ? current : next;
    setSavedProject(latest);
    setExecutors(draft => rebaseExecutorDraft(draft, draftBaseline.executors, latest.executor_ids));
    setCoordinator(value => value === draftBaseline.coordinator ? latest.coordinator?.instance_id ?? '' : value);
    setMode(value => value === draftBaseline.mode ? latest.mode : value);
    setDraftBaseline({ coordinator: latest.coordinator?.instance_id ?? '', executors: latest.executor_ids, mode: latest.mode });
    onProgress?.(latest);
  }
  async function reviewProject() { adoptProject(await apiRef.current.project(project.project_id)); void onRefresh().catch(() => undefined); }
  function joinExisting(instance: AgentInstance) {
    if (!connected || command.locked || command.conflict || selection.reading || ruleLocked || !canEditRoster) return;
    setJoinTarget(instance.instance_id); setSavedMessage('');
    command.execute(teamJoinOperation({ client: () => apiRef.current, projectId: project.project_id, instance,
      onInstance: rememberInstance, onProject: adoptProject, onStep: setAdditionStep }), result => {
      rememberInstance(result.instance); adoptProject(result.project); setJoinTarget(null); setAdditionStep(''); focusAdded.current = true;
      void onRefresh().catch(() => undefined);
    });
  }
  function discardNewDraft() { setAdding(false); setLabel(''); setRuntime(''); setModelDrafts({}); setNewInstructions(''); }
  function openSource(id: string) {
    if (!connected || command.locked || selection.reading || ruleLocked) return;
    const node = document.activeElement;
    sourceOpener.current = node instanceof HTMLElement ? { node, key: node.getAttribute('data-source-action') } : null;
    sourceReading.current = reading();
    setProfileTarget(id);
  }
  function closeSource() { focusAdded.current = profileTarget === addedId; focusSource.current = !focusAdded.current; setProfileTarget(null); }
  const sourceInstance = instances.find(instance => instance.instance_id === profileTarget);
  function openModel(id: string) {
    const instance = instanceRef.current.find(item => item.instance_id === id);
    if (!instance || !connected || command.locked || selection.reading || ruleLocked || modelTarget || instructionsBase || !modelEditable(instance)) return;
    if (onChooseModel) { onChooseModel(instance); return; }
    const node = document.activeElement;
    modelOpener.current = node instanceof HTMLElement ? { node, key: node.getAttribute('data-model-action') } : null;
    modelReading.current = reading(); setEditedModel(instance.model ?? ''); setModelBase(instance);
  }
  function showConfigurationIssues() {
    setExecutorFilter({ query: '', selectedOnly: false });
    window.requestAnimationFrame(() => {
      const id = configurationIssues[0]; const key = `${coordinator === id ? 'coordinator' : 'executor'}:${id}`;
      [...teamRoot.current?.querySelectorAll<HTMLButtonElement>('button[data-source-action]') ?? []].find(button => button.dataset.sourceAction === key)?.focus();
    });
  }
  function removeModeConflict(id: string) {
    if (conflictActionsDisabled || !canEditRoster || id === coordinator || !executors.includes(id) || !conflictsWithMode(id)) return;
    setExecutors(current => current.filter(selected => selected !== id));
    setRemovedConflict({ id, label: instances.find(instance => instance.instance_id === id)?.label ?? id });
    window.requestAnimationFrame(() => modeResolution.current?.focus({ preventScroll: true }));
  }
  function saveModel(instance: AgentInstance, next: string | null) {
    const current = instanceRef.current.find(item => item.instance_id === instance.instance_id);
    const allows = runtimeAllowsModel(runtimes.options.find(option => option.runtime === instance.runtime), isNativeRuntime(instance.runtime));
    if (!connected || command.locked || command.conflict || current?.version !== instance.version || next !== null && !allows) return;
    const body = { command_id: newId('command'), expected_version: instance.version, label: instance.label, runtime: instance.runtime, model: next };
    setAdditionStep('');
    command.execute(() => apiRef.current.saveInstance(project.project_id, instance.instance_id, body), next => { rememberInstance(next); setSavedMessage(`${next.label} 的模型已保存。`); finishModel(); void onRefresh().catch(() => undefined); });
  }
  function finishModel() {
    setModelBase(null);
    window.requestAnimationFrame(() => {
      restoreReading(modelReading.current);
      const opener = modelOpener.current;
      const restored = opener?.node.isConnected && opener.node.getAttribute('data-model-action') === opener.key ? opener.node : [...teamRoot.current?.querySelectorAll<HTMLButtonElement>('button[data-model-action]') ?? []].find(button => button.dataset.modelAction === opener?.key);
      (restored ?? teamRoot.current?.querySelector<HTMLElement>('.executor-search input') ?? teamRoot.current?.querySelector<HTMLElement>('[role="combobox"]'))?.focus({ preventScroll: true });
    });
  }
  function openInstructions(id: string) {
    const instance = instanceRef.current.find(value => value.instance_id === id);
    if (!instance || !connected || command.locked || ruleLocked || modelTarget || instructionsBase) return;
    setInstructionsBase(instance); setEditedInstructions(instance.instructions ?? ''); command.clear();
  }
  function saveInstructions() {
    const instance = instructionsBase;
    if (!instance || !connected || command.locked || command.conflict || instructionsCurrent?.version !== instance.version) return;
    const body = { command_id: newId('command'), expected_version: instance.version, label: instance.label, runtime: instance.runtime, model: instance.model, instructions: editedInstructions.trim() || null };
    command.execute(() => apiRef.current.saveInstance(project.project_id, instance.instance_id, body), next => { rememberInstance(next); setInstructionsBase(null); setSavedMessage(`${next.label} 的常驻说明已保存。`); void onRefresh().catch(() => undefined); });
  }

  const missingSelected: AgentChoiceOption[] = executors
    .filter(id => !choices.some(option => option.id === id))
    .map(id => ({ id, name: id, runtimeLabel: '已失效的助手', disabled: true, unavailableReason: '此助手已不在列表中，可取消勾选。' }));
  const allMemberChoices = [...choices, ...missingSelected];
  const filterNeedle = executorFilter.query.trim().toLocaleLowerCase();
  const visibleMembers = allMemberChoices.filter(option =>
    (!executorFilter.selectedOnly || executors.includes(option.id))
    && [option.name, option.runtimeLabel, option.detail].some(text => text?.toLocaleLowerCase().includes(filterNeedle)),
  );
  const fineDisabled = command.locked || !canChoose || !checkedProfiles || participating.some(id => profiles[id]?.capabilities.fine !== true);
  const autoDisabled = command.locked || !canChoose || !checkedProfiles || participating.some(id => profiles[id]?.capabilities.automatic !== true);
  const memberConfigDisabled = !connected || command.locked || selection.reading || !!instructionsBase;

  const addedToTeam = !!added && project.executor_ids.includes(added.instance_id);
  const createdNotice = added && <section className="instance-created" aria-label="刚创建的助手" ref={addedPanel} tabIndex={-1}>
      <div><CheckCircle2 size={18} strokeWidth={1.75} aria-hidden/><span><strong>{added.label}</strong><small>{addedToTeam ? '已加入本对话' : joinTarget === added.instance_id ? '已保存，加入未完成' : '已保存，未加入本对话'}{profiles[added.instance_id]?.configured && ` · ${isNativeRuntime(added.runtime) ? '配置来源已登记' : '启动程序已确认'}`}</small></span></div>
      <div className="instance-created-actions"><Button size="sm" onClick={() => openSource(added.instance_id)} disabled={!connected || command.locked || selection.reading}>{profiles[added.instance_id]?.configured ? sourceActionLabel(added.runtime) : '继续配置'}</Button>{!addedToTeam && added.roles.includes('executor') && <Button size="sm" variant="primary" onClick={() => joinExisting(added)} disabled={!connected || command.locked || command.conflict || selection.reading || !canEditRoster || added.availability === 'missing' || added.availability === 'unsupported'}>{joinTarget === added.instance_id ? '继续加入本对话' : '加入本对话'}</Button>}</div>
      {addedToTeam && !executors.includes(added.instance_id) && <p className="choice-help">已取消勾选，保存后移出团队。</p>}
      {!canEditRoster && <p className="choice-help">{project.roster_lock_reason ?? '暂不能调整团队。'}</p>}{(added.availability === 'missing' || added.availability === 'unsupported') && <p className="choice-help">{added.detail ?? '请先完成安装或修正启动入口，再加入团队。'}</p>}
    </section>;

  return <><div className={embedded ? 'context-team-root' : undefined} hidden={!active || !!sourceInstance} inert={!active || !!sourceInstance}><ContextSurface embedded={embedded} title="团队与模式" active={active && !sourceInstance} onClose={onClose} closeDisabled={command.locked || selection.reading || !!sourceInstance || ruleLocked} wide className="team-setup-modal"><form ref={teamRoot} onSubmit={save} onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }} className="editor-form"><div ref={teamBody} className="modal-body team-setup-body">
    {!autoTeamActive && mcp.onDemand === true && (
      <div className="flex items-center gap-2 mb-3">
        <span
          className="inline-flex items-center rounded-full border border-border/60 bg-muted px-2 py-0.5 text-[11px] font-medium text-muted-foreground"
          title="MCP 按需加载"
        >
          MCP 按需
        </span>
      </div>
    )}
    <fieldset className="coordinator-selection-fields" disabled={selection.reading || ruleLocked}>
      <CoordinatorChoice
        options={choices.filter(option => instances.find(item => item.instance_id === option.id)!.roles.includes('coordinator'))}
        value={coordinator}
        onChange={setCoordinator}
        disabled={command.locked || selection.reading}
        noneLabel="不设主控"
        reason={project.coordinator_lock_reason ?? undefined}
        onConfigure={openSource}
        configurationDisabled={memberConfigDisabled}
        onEditModel={openModel}
        modelEditing={modelTarget}
        onReloadConfiguration={id => profileReads.reload([id])}
      />

      <fieldset className="executor-choices">
        <legend>执行者</legend>
        {autoTeamActive && <p className="choice-help">当前为自动组队；勾选指定成员并保存后将切换为仅使用已选成员。</p>}
        {!canEditRoster && project.roster_lock_reason && <p className="choice-help">{project.roster_lock_reason}</p>}
        {(allMemberChoices.length > 4 || executorFilter.query) && (
          <label className="field executor-search">
            <span className="sr-only">搜索协作助手</span>
            <input
              type="search"
              value={executorFilter.query}
              onChange={event => setExecutorFilter({ query: event.target.value, selectedOnly: executorFilter.selectedOnly })}
              placeholder="搜索名称、Agent 或模型"
              onKeyDown={event => { if (event.key === 'Enter') event.preventDefault(); }}
            />
          </label>
        )}
        {allMemberChoices.length > 0 && (
          <p className="executor-selection-summary">
            <span role="status">已选 {executors.length} 位{filterNeedle && ` · 匹配 ${visibleMembers.length} 位`}</span>
            <button type="button" className="text-button" aria-pressed={executorFilter.selectedOnly} onClick={() => setExecutorFilter({ query: executorFilter.query, selectedOnly: !executorFilter.selectedOnly })}>
              {executorFilter.selectedOnly ? '查看全部' : '只看已选'}
            </button>
          </p>
        )}
        {allMemberChoices.length ? (
          <div className="team-choice-list">
            {visibleMembers.map(option => {
              const chosen = executors.includes(option.id);
              const canExecute = option.executorAllowed !== false;
              const exists = !missingSelected.some(item => item.id === option.id);
              const instance = instances.find(item => item.instance_id === option.id);
              const modelTag = instance ? displayInstanceModel(instance) : option.runtimeLabel;
              const switchDisabled = command.locked || !canEditRoster || ((option.disabled || !canExecute) && !chosen);
              return (
                <div key={option.id} className={`executor-option ${chosen ? 'chosen' : ''} ${option.disabled ? 'unavailable' : ''}`}>
                  <div className="flex items-center gap-2.5 min-w-0">
                    <AgentAvatar runtime={option.runtime}/>
                    <div className="flex flex-1 items-center gap-1.5 min-w-0">
                      <strong className="text-sm font-medium text-foreground truncate">{option.name}</strong>
                      <span className="agent-cap-pill truncate max-w-[140px]" title={modelTag}>{modelTag}</span>
                      {option.roleLabel === '仅主控' ? (
                        <CoordinatorBadge label={option.name} runtimeLabel={option.runtimeLabel} tooltip="仅主控" size="xs" focusable/>
                      ) : option.roleLabel ? (
                        <small className="text-xs text-muted-foreground shrink-0">{option.roleLabel}</small>
                      ) : null}
                    </div>
                    {exists && (
                      <span className="team-choice-actions">
                        <IconButton
                          size="xs"
                          disabled={memberConfigDisabled || !!modelTarget || !!option.modelUnavailableReason}
                          data-model-action={`executor:${option.id}`}
                          label={`${option.modelActionLabel ?? '修改模型'} ${option.name}`}
                          title={modelTarget ? '先保存或取消当前模型修改' : option.modelUnavailableReason ?? `${option.name} · ${option.modelActionLabel ?? '模型与思考'}`}
                          onClick={() => openModel(option.id)}
                          icon={<ModelBrandIcon model={instance ? effectiveInstanceModel(instance) : option.model} size={13}/>}
                        />
                        <IconButton
                          size="xs"
                          disabled={memberConfigDisabled}
                          data-source-action={`executor:${option.id}`}
                          label={`配置协作助手 ${option.name}`}
                          title={`${option.name} · ${option.configurationActionLabel ?? '配置'}`}
                          onClick={() => openSource(option.id)}
                          icon={<Settings2 size={14} strokeWidth={1.75}/>}
                        />
                      </span>
                    )}
                    {(canExecute || chosen) && (
                      <input
                        type="checkbox"
                        className="switch shrink-0"
                        role="switch"
                        aria-label={`启用协作助手 ${option.name}`}
                        checked={chosen}
                        disabled={switchDisabled}
                        onChange={event => setExecutors(event.target.checked ? [...executors, option.id] : executors.filter(id => id !== option.id))}
                      />
                    )}
                  </div>
                  {option.unavailableReason && (
                    <p className="agent-choice-status-text">{option.statusLabel ?? option.unavailableReason}</p>
                  )}
                  {exists && option.configurationError && (
                    <div className="team-profile-status has-error">
                      <span>配置读取失败</span>
                      <TechnicalDetails label="详情" values={{ 错误: option.configurationError }} />
                      <IconButton size="xs" label={`重新读取 ${option.name} 的配置`} icon={<RefreshCw size={14} strokeWidth={1.75}/>} disabled={memberConfigDisabled} onClick={() => profileReads.reload([option.id])}/>
                    </div>
                  )}
                  {exists && !option.configurationError && (option.configurationPending || option.configurationLabel) && (
                    <p className={`team-profile-status${!option.configurationPending && option.configurationWarning ? ' has-warning' : ''}`} role={option.configurationPending ? 'status' : undefined}>
                      {option.configurationPending ? '正在读取配置…' : option.configurationLabel}
                    </p>
                  )}
                </div>
              );
            })}
            {!visibleMembers.length && (
              <p className="choice-empty">{executorFilter.selectedOnly && !executors.length ? '还没有选择执行者。' : '没有匹配的执行者。'}</p>
            )}
          </div>
        ) : <div className="choice-empty"><Info size={14} strokeWidth={1.75}/>还没有已添加的助手</div>}
      </fieldset>

      <div className="mode-choice grid gap-2" role="radiogroup" aria-label="运行模式">
        <span className="text-sm font-medium text-foreground">运行模式</span>
        <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
          <button
            type="button"
            role="radio"
            aria-checked={mode === 'automatic'}
            className={`chat-choice-row runtime-quick-choice${mode === 'automatic' ? ' selected' : ''}`}
            disabled={autoDisabled}
            onClick={() => setMode('automatic')}
          >
            <span className="chat-choice-description">
              <strong>自动</strong>
              <small>授权范围内自主推进</small>
            </span>
          </button>
          <button
            type="button"
            role="radio"
            aria-checked={mode === 'fine'}
            className={`chat-choice-row runtime-quick-choice${mode === 'fine' ? ' selected' : ''}`}
            disabled={fineDisabled}
            onClick={() => setMode('fine')}
          >
            <span className="chat-choice-description">
              <strong>精细</strong>
              <small>执行前逐项确认</small>
            </span>
          </button>
        </div>
        {profilesPending && <p className="choice-help" role="status">正在读取所选助手配置…</p>}
        {!canChoose && modeLockReason && <p className="choice-help">{modeLockReason}</p>}
      </div>

      {modeConflicts.length > 0 && <Notice tone="warning" title={`这些助手不支持${modeLabel}`} className="team-mode-conflicts">
        {canChoose ? <p>{alternativeAllowed ? `可改用${alternativeMode === 'fine' ? '精细模式' : '自动模式'}，或调整这些助手。` : '请调整这些助手的配置或团队选择。'}</p> : <p>保持{modeLabel}。{modeLockReason}</p>}
        {rosterLockReason && rosterLockReason !== modeLockReason && <p>{rosterLockReason}</p>}
        <ul>{modeConflicts.map(id => {
          const instance = instances.find(item => item.instance_id === id); const profile = profiles[id];
          const isCoordinator = id === coordinator; const canRemove = canEditRoster && !isCoordinator && executors.includes(id);
          return <li key={id}><div className="team-mode-conflict-description"><strong>{instance?.label ?? id}<span>{isCoordinator ? executors.includes(id) ? '主控与执行者' : '主控' : '执行者'}</span></strong>
            <p>{profile?.capabilities[alternativeMode] === true ? `只支持${alternativeMode === 'fine' ? '精细模式' : '自动模式'}。` : `不支持${modeLabel}。`}{isCoordinator && (canChoose ? '可调整配置，或更换主控。' : '请查看配置来源。')}</p>
            {profile?.capabilities.reason && <details><summary>模式限制说明</summary><p>{profile.capabilities.reason}</p></details>}
          </div><div className="team-mode-conflict-actions">
            {instance && <Button size="sm" variant="quiet" disabled={conflictActionsDisabled} data-source-action={`conflict:${id}`} onClick={() => openSource(id)} aria-label={`${sourceActionLabel(instance.runtime)} ${instance.label}`}>{sourceActionLabel(instance.runtime)}</Button>}
            {canRemove && <Button size="sm" disabled={conflictActionsDisabled} onClick={() => removeModeConflict(id)} aria-label={`取消选择协作助手 ${instance?.label ?? id}`}>取消选择</Button>}
          </div></li>;
        })}</ul>
        {canEditRoster && modeConflicts.some(id => id !== coordinator && executors.includes(id)) && <p className="team-mode-conflict-hint">保存后生效。</p>}
      </Notice>}
      {removedConflict && !executors.includes(removedConflict.id) && coordinator !== removedConflict.id && <p ref={modeResolution} className="choice-help team-mode-resolution" role="status" tabIndex={-1}>{removedConflict.label} 已取消勾选。{project.executor_ids.includes(removedConflict.id) && '保存后更新团队。'}</p>}
      {chosenCapabilities?.reason && !modeConflicts.includes(coordinator) && <details className="coordinator-start-help"><summary>模式支持说明</summary><p className="choice-help">{chosenCapabilities.reason}</p></details>}
      {configurationIssues.length > 0 && <Notice tone="warning" compact><span>{configurationIssues.map(id => instances.find(instance => instance.instance_id === id)?.label ?? id).join('、')} 的配置待处理。</span><Button size="sm" variant="quiet" onClick={showConfigurationIssues}>查看助手</Button></Notice>}

      <div className="add-instance-section">{!adding ? <><button type="button" className="text-button" onClick={() => setAdding(true)} disabled={command.locked}><Plus size={14} strokeWidth={1.75}/>{hasNewDraft ? '继续添加' : '添加助手'}</button>{hasNewDraft && <Button size="sm" variant="quiet" onClick={discardNewDraft} disabled={command.locked}>取消新增</Button>}</> : <div className="instance-editor panel sunken" onKeyDown={event => { if (event.key === 'Enter' && event.target instanceof HTMLInputElement) event.preventDefault(); }}><h3>添加助手</h3><fieldset className="form-fields" disabled={command.locked}>
        <RuntimePicker api={api} connected={connected} options={runtimes.options} value={runtime} onChange={setRuntime} error={runtimes.error} loading={runtimes.loading} onReload={() => void runtimes.reload()} onOpenDirectory={() => { onClose(); requestNavigationAfterClose(CHANNEL_SETTINGS); }}/>
        {chosenRuntime && <ModelSelectionField api={api} projectId={project.project_id} connected={connected} runtime={runtime} value={modelAllowed ? model : ''} onChange={value => setModelDrafts(current => ({ ...current, [runtime]: value }))} choices={modelChoices} modelAllowed={modelAllowed} modelResume={chosenRuntime.model_resume} disabled={command.locked || !connected}/>}
        <details className="team-name-option"><summary>名称与说明</summary>
          <div className="grid gap-2 pt-2">
            <label className="field">名称 <span className="field-hint">可留空</span><input value={label} onChange={event => setLabel(event.target.value)} maxLength={200} placeholder={chosenRuntime?.display_name ?? '例如：方法研究 / 代码审查'}/></label>
            <label className="field">常驻说明 <span className="field-hint">最多 16000 字</span><textarea rows={3} maxLength={16000} value={newInstructions} onChange={event => setNewInstructions(event.target.value)} placeholder="每轮工作沿用的研究方向或工作约定"/></label>
          </div>
        </details>
      </fieldset><div className="instance-editor-actions">{hasNewDraft && <Button size="sm" variant="quiet" onClick={discardNewDraft} disabled={command.locked}>取消新增</Button>}<button type="button" className="button quiet small" onClick={() => setAdding(false)} disabled={command.locked}>收起</button>
        <button type="button" className="button secondary small" onClick={() => add()} disabled={!connected || command.locked || command.conflict || !chosenRuntime || !selectable(chosenRuntime)}>仅添加</button>
        <button type="button" className="button primary small" onClick={() => add(true)} disabled={!connected || command.locked || command.conflict || !chosenRuntime || !selectable(chosenRuntime) || !chosenRuntime.roles.includes('executor') || !canEditRoster}>添加并选用</button>
      </div>{chosenRuntime && !chosenRuntime.roles.includes('executor') && <p className="choice-help">此 Agent 仅支持主控。</p>}{!canEditRoster && <p className="choice-help">{rosterLockReason}</p>}</div>}{createdNotice}</div>
    </fieldset>
    {command.busy && additionStep && !modelBase && <p className="choice-help" role="status">{additionStep}</p>}
    {savedMessage && <p className="choice-help" role="status">{savedMessage}{teamDirty && ' 团队调整仍待保存。'}</p>}
    {!modelBase && <CommandNotice command={command} connected={connected} onReview={reviewProject}/>}

    <details className="runtime-details mt-4 border-t border-border/60 pt-2" open={advancedOpen} onToggle={event => setAdvancedOpen(event.currentTarget.open)}>
      <summary>
        <span>高级设置</span>
        <ChevronDown size={14} strokeWidth={1.75} aria-hidden/>
      </summary>
      <div className="grid gap-4 pt-3">
        {showScheduling && advancedOpen && (
          <TeamSchedulingControls api={api} project={project} active={active && !sourceInstance && advancedOpen} connected={connected}/>
        )}
        {mcp.onDemand !== null && (
          <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
            <span>{mcp.onDemand ? 'MCP 按需加载' : 'MCP 加载本机全部'}</span>
            <TextButton disabled={!connected || mcp.busy} onClick={() => mcp.choose(!mcp.onDemand)}>
              {mcp.onDemand ? '改为全部加载' : '改回按需加载'}
            </TextButton>
          </div>
        )}
        <RuleEnforcementSettings
          api={api}
          projectId={project.project_id}
          projectVersion={project.version}
          instances={instances}
          active={active && !sourceInstance}
          connected={connected}
          disabled={command.locked || selection.reading || !!modelTarget || !!instructionsBase}
          onFailure={onFailure}
          onPendingChange={setRuleLocked}
          onSaved={() => void reviewProject().catch(error => onFailure(asApiError(error)))}
        />
        {instances.length > 0 && (
          <section className="grid gap-2" aria-label="助手常驻说明">
            <h3 className="text-sm font-medium text-foreground m-0">常驻说明</h3>
            <div className="grid gap-1.5">
              {instances.map(instance => (
                <div key={instance.instance_id} className="flex items-center justify-between gap-2 rounded-md border border-border/50 px-2.5 py-1.5">
                  <div className="flex items-center gap-2 min-w-0">
                    <AgentAvatar runtime={instance.runtime}/>
                    <span className="text-sm text-foreground truncate">{instance.label}</span>
                    {instance.instructions && <span className="agent-cap-pill">已设置</span>}
                  </div>
                  <Button
                    size="sm"
                    variant="quiet"
                    icon={<NotebookPen size={14} strokeWidth={1.75} aria-hidden/>}
                    disabled={memberConfigDisabled || !!modelTarget}
                    aria-label={`${instance.instructions ? '编辑' : '添加'} ${instance.label} 的常驻说明`}
                    onClick={() => openInstructions(instance.instance_id)}
                  >
                    {instance.instructions ? '编辑说明' : '添加说明'}
                  </Button>
                </div>
              ))}
            </div>
          </section>
        )}
      </div>
    </details>

    {selection.readError && <Notice tone="error" role="alert" title="保存失败，请重试。" detail={selection.readError}/>}
  </div>
  {instructionsBase && <div className="team-model-dock"><InstanceInstructionsEditor base={instructionsBase} current={instructionsCurrent} value={editedInstructions} onChange={setEditedInstructions} disabled={!connected || command.locked || command.conflict} busy={command.busy} onSave={saveInstructions} onCancel={() => { setInstructionsBase(null); command.clear(); }} onAdopt={useSaved => { if (!instructionsCurrent || command.locked) return; setInstructionsBase(instructionsCurrent); if (useSaved) setEditedInstructions(instructionsCurrent.instructions ?? ''); command.clear(); }}/><CommandNotice command={command} connected={connected} onReview={onRefresh}/></div>}
  {modelBase && <div className="team-model-dock"><TeamModelEditor api={api} projectId={project.project_id} connected={connected} base={modelBase} current={modelCurrent} value={editedModel} onChange={setEditedModel}
    choices={instances.filter(item => item.runtime === modelBase.runtime).flatMap(item => item.model ? [item.model] : [])}
    modelAllowed={runtimeAllowsModel(runtimes.options.find(option => option.runtime === modelBase.runtime), isNativeRuntime(modelBase.runtime))} modelResume={runtimes.options.find(option => option.runtime === modelBase.runtime)?.model_resume}
    disabled={!connected || command.locked} cancelDisabled={command.locked} conflict={command.conflict} onSave={next => saveModel(modelBase, next)} onCancel={() => { finishModel(); command.clear(); }}
    onAdopt={useSaved => { if (!connected || command.locked || !modelCurrent) return; setModelBase(modelCurrent); if (useSaved) setEditedModel(modelCurrent.model ?? ''); command.clear(); }}/><CommandNotice command={command} connected={connected} onReview={onRefresh}/></div>}
  <footer className="modal-footer"><span className="footer-context">{instructionsBase ? '先保存或取消说明修改' : modelTarget ? '先保存或取消模型修改' : hasNewDraft ? '先保存或取消新增实例' : teamDirty ? '调整尚未保存' : '团队已保存'}</span>{embedded && teamDirty && !modelTarget && !instructionsBase && !hasNewDraft && <Button size="sm" variant="quiet" onClick={resetTeam} disabled={command.locked || selection.reading || ruleLocked}>还原选择</Button>}<button type="button" className="button secondary" onClick={onClose} disabled={command.locked || selection.reading || ruleLocked}>{embedded ? '收起' : '返回'}</button><button className="button primary" disabled={!connected || !canSave || command.locked || command.conflict || !modeAllowed || selection.reading || ruleLocked || !!modelTarget || !!instructionsBase || hasNewDraft || !teamDirty}>{selection.reading || command.busy ? '保存中…' : '保存协作选择'}</button></footer></form></ContextSurface></div>{sourceInstance && <InstanceSourceDialog embedded={embedded} active={active} navigationError={navigationError} api={api} projectId={project.project_id} instance={sourceInstance} connected={connected} onClose={closeSource} onSaved={next => { rememberInstance(next); closeSource(); profileReads.reload([next.instance_id]); if (joinTarget === next.instance_id && !command.conflict) joinExisting(next); void onRefresh().catch(() => undefined); }} onFailure={onFailure} onRefresh={onRefresh} onManageChannels={() => { if (onManageChannels) onManageChannels(sourceInstance); else { closeSource(); onClose(); requestNavigationAfterClose(CHANNEL_SETTINGS); } }}/>}</>;
}

function authorizationSettings(project: ProjectSnapshot) {
  const value = project.authorization;
  return { native_config: value.native_config, model_calls: value.model_calls, max_turns: value.max_turns, reported_budget: value.reported_budget ?? { tokens: null, cost_usd: null } };
}

export function AuthorizationDialog({ api, configApi, project, connected, onClose, onSaved, onFailure, onRefresh, setupProgress, embedded = false, active = true, onPendingChange, instances }: {
  api: ApiClient; project: ProjectSnapshot; connected: boolean; onClose: () => void; onSaved: (project: ProjectSnapshot) => void; onFailure: (error: ApiError) => void; onRefresh: () => Promise<void>;
  configApi?: AgentConfigApi;
  setupProgress?: ReactNode; embedded?: boolean; active?: boolean; onPendingChange?: (pending: boolean) => void;
  instances?: AgentInstance[];
}) {
  const command = useCommand(onFailure);
  const [concurrencyLocked, setConcurrencyLocked] = useState(false);
  const [pricingLocked, setPricingLocked] = useState(false); const ancillaryLocked = concurrencyLocked || pricingLocked;
  const apiRef = useLatest(api);
  const scope = JSON.stringify([project.project_id, project.conversation_id ?? 'default']);
  const [base, setBase] = useContextDraft(scope, 'usage-base', () => authorizationSettings(project), embedded); const [reviewed, setReviewed] = useState<ProjectSnapshot | null>(null);
  const current = reviewed && reviewed.project_id === project.project_id && reviewed.conversation_id === project.conversation_id && BigInt(reviewed.version) > BigInt(project.version) ? reviewed : project;
  const needsReview = !sameDraftValue(authorizationSettings(current), base);
  const [nativeConfig, setNativeConfig] = useContextDraft(scope, 'usage-native', () => project.authorization.native_config, embedded); const [modelCalls, setModelCalls] = useContextDraft(scope, 'usage-model-calls', () => project.authorization.model_calls, embedded);
  const [limitTurns, setLimitTurns] = useContextDraft(scope, 'usage-limited', () => project.authorization.max_turns > 0, embedded);
  const [maxTurns, setMaxTurns] = useContextDraft(scope, 'usage-turns', () => project.authorization.max_turns || Math.max(100, project.authorization.used_turns + 10), embedded);
  const [reportedLimits, setReportedLimits] = useContextDraft(scope, 'usage-reported', () => project.authorization.reported_budget ?? { tokens: null, cost_usd: null }, embedded);
  const dirty = !sameDraftValue(base, { native_config: nativeConfig, model_calls: modelCalls, max_turns: limitTurns ? maxTurns : 0, reported_budget: reportedLimits });
  useContextDraftWork(scope, 'usage', `${project.conversation_name ?? project.name} · 用量设置`, dirty, embedded);
  useEffect(() => { onPendingChange?.(command.locked || ancillaryLocked); return () => onPendingChange?.(false); }, [command.locked, ancillaryLocked, onPendingChange]);
  useEffect(() => {
    if (dirty || !needsReview || command.locked) return;
    const next = authorizationSettings(current); setBase(next); setNativeConfig(next.native_config); setModelCalls(next.model_calls); setLimitTurns(next.max_turns > 0); setMaxTurns(next.max_turns || Math.max(100, current.authorization.used_turns + 10)); setReportedLimits(next.reported_budget);
  }, [dirty, needsReview, command.locked, current, setBase, setNativeConfig, setModelCalls, setLimitTurns, setMaxTurns, setReportedLimits]);
  const budgetReason = reportedBudgetReason(current.reported_budget);
  const validTurns = !limitTurns || Number.isInteger(maxTurns) && maxTurns >= Math.max(1, current.authorization.used_turns) && maxTurns <= 10000;
  function resetUsage() {
    if (command.locked || ancillaryLocked) return;
    const saved = authorizationSettings(current); setBase(saved); setNativeConfig(saved.native_config); setModelCalls(saved.model_calls);
    setLimitTurns(saved.max_turns > 0); setMaxTurns(saved.max_turns || Math.max(100, current.authorization.used_turns + 10)); setReportedLimits(saved.reported_budget); command.clear();
  }
  function submit(event: FormEvent) {
    event.preventDefault(); if (!connected || command.locked || ancillaryLocked || command.conflict || needsReview || !current.available_actions.includes('authorize') || !validTurns || !validReportedLimits(reportedLimits)) return;
    const body = { command_id: newId('command'), expected_version: current.version, allow_native_config: nativeConfig, allow_model_calls: modelCalls, max_turns: limitTurns ? maxTurns : 0, reported_budget: reportedLimits };
    command.execute(() => apiRef.current.authorize(project.project_id, body), next => { setBase(authorizationSettings(next)); setReviewed(next); onSaved(next); });
  }
  return <ContextSurface embedded={embedded} active={active} title="用量设置" subtitle={setupProgress} onClose={onClose} closeDisabled={command.locked || ancillaryLocked}><form className="editor-form" onSubmit={submit}>
    <div className="modal-body">
      <p className="form-intro">默认不限轮次和费用。</p>
      <fieldset className="authorization-options" disabled={command.locked || ancillaryLocked}>
        <label><input type="checkbox" checked={limitTurns} onChange={event => setLimitTurns(event.target.checked)}/><span><strong>设置轮次上限</strong></span></label>
        {limitTurns && <label className="field">轮次上限<input type="number" min={Math.max(1, current.authorization.used_turns)} max="10000" required value={maxTurns} onChange={event => setMaxTurns(Number(event.target.value))}/></label>}
        <ReportedBudgetFields value={reportedLimits} onChange={setReportedLimits}/>
        <details className="authorization-report" open={!nativeConfig || !modelCalls}><summary>Agent 使用开关</summary>
          <label><input type="checkbox" checked={nativeConfig} onChange={event => setNativeConfig(event.target.checked)}/><span>使用已有配置</span></label>
          <label><input type="checkbox" checked={modelCalls} onChange={event => setModelCalls(event.target.checked)}/><span>启用 Agent</span></label>
        </details>
      </fieldset>
      <p className="authorization-usage">已使用 {turnUsage(current.authorization)}</p>
      <details className="authorization-report"><summary>用量明细</summary><ReportedBudgetSummary budget={current.reported_budget}/></details>
      <UsagePricingSettings api={api} configApi={configApi} projectId={project.project_id} conversationId={project.conversation_id} conversationName={project.conversation_name ?? project.name} instances={instances} active={active} connected={connected} disabled={command.locked || concurrencyLocked} retained={embedded} onFailure={onFailure} onPendingChange={setPricingLocked} onSaved={() => { void onRefresh().catch(() => undefined); }}/>
      <ServiceConcurrencySettings api={api} projectId={project.project_id} instances={instances} active={active} connected={connected} disabled={command.locked || pricingLocked} onFailure={onFailure} onPendingChange={setConcurrencyLocked}/>
      {budgetReason && <p className="notice warning" role="status">{budgetReason}</p>}
      <CommandNotice command={command} connected={connected || command.uncertain} onReview={async () => { await onRefresh(); setReviewed(await apiRef.current.project(project.project_id)); }}/>
      <CommandAuthentication error={command.error}/>
      {needsReview && <section className="conflict-review panel sunken" aria-label="核对当前设置"><h3>设置已更新</h3><p>已使用 {turnUsage(current.authorization)}。</p><p>已保存上限：token {current.authorization.reported_budget?.tokens ?? '不限'} · USD {current.authorization.reported_budget?.cost_usd ?? '不限'}。</p><button type="button" className="button secondary" disabled={command.locked || !connected} onClick={() => { setBase(authorizationSettings(current)); command.clear(); }}>保留我的填写</button></section>}
    </div>
    <footer className="modal-footer">{embedded && (dirty || needsReview) && <Button size="sm" variant="quiet" onClick={resetUsage} disabled={command.locked || ancillaryLocked}>还原设置</Button>}<button type="button" className="button secondary" onClick={onClose} disabled={command.locked || ancillaryLocked}>{embedded ? '收起' : '取消'}</button><button className="button primary" disabled={!connected || command.locked || ancillaryLocked || command.conflict || needsReview || !current.available_actions.includes('authorize') || !validTurns || !validReportedLimits(reportedLimits) || embedded && !dirty}>{command.busy ? '保存中…' : '保存对话设置'}</button></footer>
  </form></ContextSurface>;
}

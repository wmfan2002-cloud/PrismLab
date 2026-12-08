import { useEffect, useId, useRef, useState, type FormEvent, type KeyboardEvent, type ReactNode } from 'react';
import { ArrowLeft, Box, Check, ChevronRight, CopyPlus, Info, LoaderCircle, Lock, RefreshCw, Search, Settings2, SquarePen, Star, TriangleAlert, X } from 'lucide-react';
import { EffortGlyph } from './EffortGlyph';
import ModelBrandIcon, { resolveModelBrand } from './ModelBrandIcon';
import { ApiError, newId, type ApiClient } from '../api';
import { Button, ErrorDetail, IconButton, Modal, TextButton, publishToast } from '../ui';
import CommandNotice from './CommandNotice';
import { composingKey, enterChoices, navigateChoices } from './ComposerSelectors';
import { useCommand, useLatest } from './useCommand';
import { instanceRuntimeLabel, isNativeRuntime, PRESERVED_MODEL_HINT } from './labels';
import { useDefaultSource } from './defaultSource';
import { retryOnceOnInstanceConflict } from './versionRetry';
import { AMP_MODE_HINT, modelDefault, modelTerm, runtimeAllowsModel } from './runtimeModel';
import type { AgentInstance } from './types';
import { modelCombination, modelCombinationEffort, modelEffortLabel, modelSource, modelSourceLabel, shortModelName, useModelPreferences, type ModelCombination, type ModelSource } from './modelPreferences';
import type { AgentConfigApi } from '../settings/api';
import { channelModelId, channelSource, configuredChannelModels, modelWriter, sourceChannel, useModelChannels } from './modelChannels';
import ModelCombinationDialog, { type ModelCombinationProgress } from './ModelCombinationDialog';
import { useNativeModels, type NativeModelMetadata } from './nativeModels';

/** Saved same-runtime choices, not a discovered model catalog or a compatibility guarantee. */
export function configuredModelChoices(instance: AgentInstance, instances: AgentInstance[]) {
  return [...new Set([instance, ...instances.filter(item => item.runtime === instance.runtime)].flatMap(item => item.model ? [item.model] : []))];
}

function compactMetadataTag(metadata?: NativeModelMetadata): string | null {
  if (!metadata) return null;
  const parts: string[] = [];
  if (metadata.context_tokens !== undefined) {
    const value = metadata.context_tokens;
    parts.push(value < 1000 ? `${value}` : value >= 1_000_000 ? `${Number((value / 1_000_000).toFixed(1))}M` : `${Number((value / 1000).toFixed(0))}K`);
  }
  if (metadata.reasoning === false) parts.push('无推理');
  return parts.length ? parts.join(' · ') : null;
}

const NO_MODEL_SELECTION = '暂未接入此 Agent 的模型切换，沿用默认配置。';

/**
 * Choosing a row saves it with the opening revision. Search never saves its text; custom IDs require manual entry.
 * Conflicts and uncertain results keep the picker open with the exact request (CommandNotice).
 */
export default function ChatModelPicker({ api, configApi, projectId, instance, instances, connected, onClose, onSaved, onRefresh, onFailure, anchor, source, onConfigureSource, sessionActive = false, pendingRestart = false, trackSettingsCommit }: {
  api: ApiClient; projectId: string; instance: AgentInstance; instances: AgentInstance[]; connected: boolean;
  onClose: () => void; onSaved: (instance: AgentInstance) => void; onRefresh: () => Promise<void>; onFailure: (error: ApiError) => void;
  anchor?: HTMLElement | null;
  source?: ModelSource;
  onConfigureSource?: () => void;
  configApi?: AgentConfigApi;
  /** True when the session is actively running so a reload caveat is genuinely relevant. */
  sessionActive?: boolean;
  /** True when a prior config change already has a pending restart for this instance. */
  pendingRestart?: boolean;
  trackSettingsCommit?: <T>(task: () => Promise<T>) => Promise<T>;
}) {
  const runTrackedCommit = <T,>(task: () => Promise<T>): Promise<T> =>
    trackSettingsCommit ? trackSettingsCommit(task) : task();
  // Freeze the opening revision. A poll must not silently authorize overwriting a concurrent instance edit.
  const [base, setBase] = useState(instance);
  const term = modelTerm(base.runtime);
  const [query, setQuery] = useState('');
  const [manual, setManual] = useState(false); const [customModel, setCustomModel] = useState('');
  const customInput = useRef<HTMLInputElement>(null);
  const [effort, setEffort] = useState<string | null>(instance.reasoning_effort ?? null);
  const [pending, setPending] = useState<string | null | undefined>(undefined);
  const [pendingEffort, setPendingEffort] = useState<string | null | undefined>(undefined);
  const [cloning, setCloning] = useState<string | null>(null);
  const composing = useRef(false);
  const search = useRef<HTMLInputElement>(null); const list = useRef<HTMLDivElement>(null); const listId = useId(); const groupId = useId(); const configuredId = useId();
  const command = useCommand(onFailure); const apiRef = useLatest(api);
  const preferences = useModelPreferences();
  const channels = useModelChannels(configApi, connected); const writer = modelWriter(base.runtime);
  const [origin, setOrigin] = useState('native');
  const [combinationTarget, setCombinationTarget] = useState<ModelCombination | null>(null);
  const [partialCombination, setPartialCombination] = useState<{ selection: ModelCombination; progress: ModelCombinationProgress } | null>(null);
  const recordedSource = source ?? modelSource(base);
  const catalog = useNativeModels(api, projectId, base.runtime, connected, onFailure, base);
  const resolvedDefault = catalog.value?.default_model?.trim() || base.configured_model?.trim() || null;
  const defaultModel = modelDefault(base.runtime, resolvedDefault);
  const defaultDisplayLabel = resolvedDefault
    ? (catalog.items.find(item => item.id === resolvedDefault)?.label ?? resolvedDefault)
    : defaultModel;
  const runtime = catalog.runtime;
  // Until the catalog answers, only built-in runtimes may save a model; typing stays possible meanwhile.
  const modelAllowed = runtimeAllowsModel(runtime, isNativeRuntime(base.runtime));
  const noModelSelection = !modelAllowed && !(catalog.loading && !runtime);
  const inputEnabled = !noModelSelection;
  const currentModel = base.model ?? null;
  const currentEffort = base.reasoning_effort ?? null;
  const sessionThinking = runtime?.reasoning_selection === 'session_config' || runtime?.reasoning_selection === 'pi_rpc';
  // What "inherit" amounts to, where the Agent's own configuration says: a high level there makes every turn slow.
  const nativeThinking = catalog.value?.default_thinking ?? null;
  const inheritLabel = `${sessionThinking ? '沿用会话设置' : '沿用原生'}${nativeThinking ? `（${modelEffortLabel(nativeThinking)}）` : ''}`;
  // Session options belong to the current model only. Other rows can use
  // their own local metadata, never another model's live menu.
  function reasoningFor(model: string | null) {
    return (model === currentModel ? catalog.value?.thinking : null)
      ?? catalog.items.find(item => item.id === (model ?? resolvedDefault))?.thinking;
  }
  function metadataFor(model: string | null) { return sourceChannel(recordedSource) ? undefined : catalog.items.find(item => item.id === (model ?? resolvedDefault))?.metadata; }
  function optionsFor(model: string | null) {
    return reasoningFor(model)?.options ?? runtime?.reasoning_efforts?.map(value => ({ value, label: value })) ?? [];
  }
  function suggestedEffort(model: string | null, selected = effort) {
    const known = reasoningFor(model);
    return model !== currentModel && selected !== null && known && !known.options.some(option => option.value === selected) ? null : selected;
  }
  const combination = (model: string | null, selectedEffort = suggestedEffort(model)) => modelCombination(base, model, recordedSource, selectedEffort);
  const currentCombination = combination(currentModel, currentEffort);
  const currentKey = currentCombination.key;
  const thinking = reasoningFor(currentModel);
  const effortOptions = optionsFor(currentModel);
  const supportsEffort = (value: string | null, model = currentModel) => value === null || (value === currentEffort && (model === currentModel || !reasoningFor(model))) || (reasoningFor(model)?.selectable !== false && metadataFor(model)?.reasoning !== false && optionsFor(model).some(option => option.value === value));
  const slowInherit = effort === null && nativeThinking !== null && thinking?.selectable !== false && ['high', 'xhigh', 'max', 'ultra'].includes(nativeThinking);
  const effortStatus = catalog.error ? '思考选项没有载入'
    : metadataFor(currentModel)?.reasoning === false ? '当前模型不支持思考深度'
    : thinking?.selectable === false ? (thinking.options.length ? '暂未接入原生思考切换入口' : '未取得可用思考档位')
    : runtime?.reasoning_selection === 'not_integrated' ? '此 Agent 暂未接入思考深度设置'
    : catalog.loading && effortOptions.length === 0 ? '正在读取思考选项…'
    : thinking ? (thinking.current != null && thinking.current !== effort ? `会话当前：${modelEffortLabel(thinking.current)}` : '')
    : effortOptions.length > 0 ? (slowInherit ? `默认为「${modelEffortLabel(nativeThinking)}」` : '')
    : runtime?.reasoning_selection === 'session_config' ? '连接会话后读取原生思考选项'
    : '未取得当前模型的思考选项';
  const draft = query.trim();
  const customDraft = customModel.trim();
  const nativeLabels = new Map(catalog.items.map(item => [item.id, item.label]));
  const choices = [...new Set([...catalog.items.map(item => item.id), ...configuredModelChoices(base, instances)])];
  const needle = draft.toLocaleLowerCase();
  const matches = choices.filter(model => `${model} ${nativeLabels.get(model) ?? ''}`.toLocaleLowerCase().includes(needle));
  const availableChannelModels = configuredChannelModels(base.runtime, channels.channels);
  const channelSources = writer ? channels.channels.filter(channel => availableChannelModels.some(item => item.channel.id === channel.id)) : [];
  const matchesCombination = (item: ModelCombination) => item.runtime === base.runtime && item.key !== currentKey && (origin === 'native' ? (!sourceChannel(item.source) || !channelSources.some(channel => channel.id === sourceChannel(item.source)?.id)) : sourceChannel(item.source)?.id === origin) && `${item.channelModel ?? item.model ?? defaultModel} ${item.source.label} ${modelEffortLabel(modelCombinationEffort(item))}`.toLocaleLowerCase().includes(needle);
  const favoriteItems = preferences.favorites.filter(matchesCombination);
  const recentItems = preferences.recent.filter(item => matchesCombination(item) && !favoriteItems.some(value => value.key === item.key));
  const preferredKeys = new Set([...favoriteItems, ...recentItems].map(item => item.key));
  const showSearch = !!query || choices.length > 4 || channelSources.length > 0 || (favoriteItems.length + recentItems.length) > 0;
  const modelNames = new Map<string, Set<string>>();
  for (const model of [...choices, ...preferences.favorites.concat(preferences.recent).filter(item => item.runtime === base.runtime).flatMap(item => item.model ? [item.model] : []), ...availableChannelModels.map(item => item.model.id)]) {
    const name = shortModelName(model);
    modelNames.set(name, (modelNames.get(name) ?? new Set()).add(model));
  }
  const busy = command.locked;
  const refreshing = catalog.loading || origin !== 'native' && channels.loading;
  function refreshChoices() { catalog.reload(); if (origin !== 'native') channels.reload(); }
  const blocked = (model: string | null, selectedEffort = suggestedEffort(model)) => busy || !supportsEffort(selectedEffort, model) || ((model !== currentModel || selectedEffort !== currentEffort) && (!connected || command.conflict || (model !== currentModel && model !== null && !modelAllowed)));
  function choose(model: string | null, selected = combination(model), appliedCombination = false) {
    if (busy) return;
    const selectedEffort = modelCombinationEffort(selected);
    if (blocked(model, selectedEffort)) return;
    if (model === currentModel && selectedEffort === currentEffort) { preferences.remember(selected); if (appliedCombination) { void onRefresh(); onSaved(base); } else onClose(); return; }
    setPending(model);
    const effortChanged = selectedEffort !== currentEffort;
    const initialBody = {
      command_id: newId('command'),
      expected_version: base.version,
      label: base.label,
      runtime: base.runtime,
      model,
      ...(effortChanged ? { reasoning_effort: selectedEffort } : {}),
    };
    command.execute(
      () => runTrackedCommit(() => retryOnceOnInstanceConflict(
        apiRef.current,
        projectId,
        base.instance_id,
        () => apiRef.current.saveInstance(projectId, base.instance_id, initialBody),
        fresh => {
          if (fresh.runtime !== base.runtime) return null;
          setBase(fresh);
          return () => apiRef.current.saveInstance(projectId, fresh.instance_id, {
            command_id: newId('command'),
            expected_version: fresh.version,
            label: fresh.label,
            runtime: fresh.runtime,
            model,
            ...(effortChanged ? { reasoning_effort: selectedEffort } : {}),
          });
        },
      )),
      value => { setPendingEffort(undefined); preferences.remember(selected); onSaved(value); },
    );
  }
  function uniqueCloneLabel(model: string) {
    const baseLabel = `${instanceRuntimeLabel(base)} · ${shortModelName(model)}`;
    const existing = new Set(instances.map(item => item.label));
    if (!existing.has(baseLabel)) return baseLabel;
    let index = 2;
    while (existing.has(`${baseLabel} (${index})`)) index += 1;
    return `${baseLabel} (${index})`;
  }
  function cloneWithModel(model: string, selectedEffort: string | null) {
    if (busy || !connected || !modelAllowed || !supportsEffort(selectedEffort, model)) return;
    const id = newId('instance');
    const label = uniqueCloneLabel(model);
    const body = {
      command_id: newId('command'),
      expected_version: '0',
      label,
      runtime: base.runtime,
      model,
      ...(selectedEffort !== null ? { reasoning_effort: selectedEffort } : {}),
    };
    setCloning(model);
    setPending(undefined);
    setPendingEffort(undefined);
    command.execute(async () => {
      const created = await apiRef.current.saveInstance(projectId, id, body);
      try {
        return await useDefaultSource(apiRef.current, projectId, created, newId('command'));
      } catch {
        return created;
      }
    }, created => {
      setCloning(null);
      preferences.remember(combination(model, selectedEffort));
      void onRefresh();
      publishToast({
        id: `clone-instance-${created.instance_id}`,
        message: `已另建助手「${created.label}」，可与原助手同时使用。`,
        tone: 'success',
        durationMs: 4500,
      });
    });
  }
  function chooseEffort(nextEffort: string | null) {
    if (busy) return;
    if (manual) { setEffort(nextEffort); return; }
    if (nextEffort === currentEffort) { setEffort(nextEffort); return; }
    if (blocked(currentModel, nextEffort)) return;
    setEffort(nextEffort);
    setPendingEffort(nextEffort);
    choose(currentModel, combination(currentModel, nextEffort));
  }
  function chooseCombination(item: ModelCombination) {
    if (busy || blocked(item.model, modelCombinationEffort(item))) return;
    setPendingEffort(undefined);
    if (configApi && writer && sourceChannel(item.source)) { command.clear(); setCombinationTarget(item); }
    else choose(item.model, modelCombination(base, item.model, recordedSource, modelCombinationEffort(item)));
  }
  function submit(event: FormEvent) {
    event.preventDefault();
    if (composing.current || !manual || !customDraft) return;
    setPendingEffort(undefined);
    choose(customDraft);
  }
  function searchKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (composingKey(event, composing.current)) return;
    if (needle && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
      event.preventDefault();
      const found = Array.from(list.current?.querySelectorAll<HTMLElement>('[data-search-match="true"]') ?? []);
      (event.key === 'ArrowDown' ? found[0] : found.at(-1))?.focus();
      return;
    }
    if (enterChoices(event, list.current) || event.key !== 'Enter') return;
    event.preventDefault();
    if (!needle) { list.current?.querySelector<HTMLElement>('[aria-selected="true"]')?.focus(); return; }
    list.current?.querySelector<HTMLElement>('[data-search-match="true"]:not([aria-disabled="true"])')?.click();
  }
  useEffect(() => {
    if (manual) customInput.current?.focus();
    else if (showSearch) search.current?.focus();
    else list.current?.querySelector<HTMLElement>('[aria-selected="true"]')?.focus();
  }, [manual]);
  // The capability read can arrive after the search field was focused; a disabled field must not strand focus.
  useEffect(() => {
    if (inputEnabled) return;
    if (manual) { setManual(false); return; }
    if (!list.current) return;
    if (document.activeElement === search.current || document.activeElement === document.body) list.current.querySelector<HTMLElement>('[data-native-model="true"]')?.focus();
  }, [inputEnabled, manual]);
  useEffect(() => {
    if (origin !== 'native' && !channelSources.some(channel => channel.id === origin)) setOrigin('native');
  }, [origin, channelSources]);
  useEffect(() => {
    if (!command.busy) { setPendingEffort(undefined); setCloning(null); }
  }, [command.busy]);
  async function review() {
    const directory = await apiRef.current.instances(projectId);
    const latest = directory.items.find(item => item.instance_id === base.instance_id);
    if (!latest) throw new ApiError('not_found', '此实例已不在当前对话中，请重新选择。', 404);
    setBase(latest); setEffort(latest.reasoning_effort ?? null); setPendingEffort(undefined); await onRefresh();
  }
  function combinationDetail(item: ModelCombination) {
    const version = sourceChannel(item.source)?.version;
    return `${modelSourceLabel(item.source)}${version ? ` · v${version}` : ''} · 思考 ${modelEffortLabel(modelCombinationEffort(item))}`;
  }
  function row(model: string | null, label: string, meta: string | null, icon: ReactNode, remembered?: ModelCombination, current = false) {
    const item = current ? currentCombination : remembered ?? combination(model); const selectedEffort = modelCombinationEffort(item); const selected = item.key === currentKey; const saving = command.busy && pending === model && pendingEffort === undefined; const off = (model !== null && noModelSelection) || !supportsEffort(selectedEffort, model);
    const canPreviewCombination = !current && !!remembered && !!configApi && !!writer && !!sourceChannel(item.source);
    const favorite = preferences.favorites.some(value => value.key === item.key);
    const modelOnly = !current && !!remembered && (!supportsEffort(selectedEffort, model) || !canPreviewCombination && selectedEffort !== currentEffort);
    const onlyModelEffort = suggestedEffort(model, currentEffort);
    const resetsEffort = !current && !remembered && effort !== null && selectedEffort === null;
    const modelMetadata = sourceChannel(item.source) ? undefined : catalog.items.find(value => value.id === (model ?? resolvedDefault))?.metadata;
    const compactTag = compactMetadataTag(modelMetadata);
    const duplicateShort = !!model && (modelNames.get(shortModelName(model))?.size ?? 0) > 1;
    const displayName = model ? (!remembered && nativeLabels.get(model)) || shortModelName(label) : label;
    const optionTitle = `${item.agentLabel} · ${modelSourceLabel(item.source)} · 思考 ${modelEffortLabel(selectedEffort)}`;
    // The current model can retain a historical channel source after the native configuration changes.
    const previewCurrent = current && !!configApi && !!writer && !!sourceChannel(item.source);
    const searchMatch = !!needle && `${label} ${model ?? defaultModel} ${item.channelModel ?? ''} ${current ? '' : meta ?? ''}`.toLocaleLowerCase().includes(needle);
    const option = <button type="button" role="option" tabIndex={-1} data-autofocus={!showSearch && selected ? true : undefined} data-search-match={searchMatch || undefined} data-native-model={model === null || undefined} aria-label={`${label}${meta ? ` ${meta}` : ''}`} aria-selected={selected} aria-disabled={blocked(model, selectedEffort) || undefined} aria-busy={saving || undefined}
      title={optionTitle}
      className={['choice-popover-option', selected && 'selected', off && 'unavailable'].filter(Boolean).join(' ')} onClick={() => { setPendingEffort(undefined); if (current) choose(model, item); else if (remembered) chooseCombination(item); else choose(model); }}>
      {icon}
      <span className="choice-popover-text">
        <span className="model-choice-primary">
          <strong title={model ?? resolvedDefault ?? undefined}>{displayName}</strong>
          {compactTag && <small className="model-choice-meta-tag">{compactTag}</small>}
        </span>
        {duplicateShort && <span className="model-choice-id">{model}</span>}
        {meta && <span className="model-choice-sub" title={meta}>{meta}</span>}
        {resetsEffort && <span className="model-choice-sub">思考深度改为默认</span>}
      </span>
      {saving ? <LoaderCircle size={15} className="spin choice-popover-mark" aria-hidden/> : off ? <Lock size={14} className="choice-popover-mark" aria-hidden/> : selected ? <Check size={16} className="choice-popover-mark" aria-hidden/> : canPreviewCombination && <ChevronRight size={16} className="choice-popover-mark" aria-hidden/>}
    </button>;
    const canCloneModel = !current && !!model && inputEnabled && modelAllowed && supportsEffort(selectedEffort, model) && !sourceChannel(item.source);
    return <div key={item.key} className="model-choice-with-favorite">
      {option}
      <span className="model-choice-actions">
        {previewCurrent && <IconButton size="xs" className="model-action-secondary" label="预览此渠道组合" icon={<Settings2 size={14}/>} disabled={!connected || busy || command.conflict} onClick={() => chooseCombination(item)}/>}
        {modelOnly && <IconButton size="xs" className="model-action-secondary" label={`仅使用模型 ${label}`} icon={<Box size={14}/>} disabled={blocked(model, onlyModelEffort)} onClick={() => { setPendingEffort(undefined); choose(model, combination(model, onlyModelEffort)); }}/>}
        {canCloneModel && <IconButton size="xs" className="model-action-secondary" label={`用 ${displayName} 另建同款助手`} title="用此模型另建同款助手（保留当前助手不变）" icon={<CopyPlus size={14}/>} busy={command.busy && cloning === model} disabled={busy || !connected} onClick={() => cloneWithModel(model, selectedEffort)}/>}
        <IconButton size="xs" className={favorite ? 'model-favorite-active' : 'model-action-secondary'} label={`${favorite ? '取消收藏' : '收藏'} ${label} 配置组合`} title={favorite ? '取消收藏' : '收藏'} aria-pressed={favorite} disabled={busy} onClick={() => preferences.toggle(item)} icon={<Star size={14} fill={favorite ? 'currentColor' : 'none'}/>}/>
      </span>
    </div>;
  }

  const modelGlyph = (modelId: string | null | undefined, label?: string | null) => {
    const target = modelId && resolveModelBrand(modelId)
      ? modelId
      : label && resolveModelBrand(label)
        ? label
        : (modelId ?? label ?? null);
    return <span className="choice-popover-glyph"><ModelBrandIcon model={target} size={14}/></span>;
  };
  const users = (model: string) => instances.filter(item => item.runtime === base.runtime && item.model === model && item.instance_id !== base.instance_id).map(item => item.label);
  const channelModels = availableChannelModels.filter(({ channel, model }) => channel.id === origin && `${model.id} ${model.label ?? ''} ${channel.name}`.toLocaleLowerCase().includes(needle));
  const remaining = origin === 'native' ? matches.filter(model => model !== currentModel && !preferredKeys.has(combination(model).key)) : [];
  const remainingChannelModels = channelModels.filter(({ channel, model }) => { const key = modelCombination(base, channelModelId(base.runtime, model.id), channelSource(channel), effort, model.id).key; return key !== currentKey && !preferredKeys.has(key); });
  const preferredGroups: { title: string; items: ModelCombination[] }[] = [{ title: '收藏组合', items: favoriteItems }, { title: '最近选择', items: recentItems }];

  const effortPills: { value: string | null; label: string; title?: string; disabled: boolean }[] = [
    { value: null, label: '默认', title: inheritLabel, disabled: busy || !connected || command.conflict },
    ...(effort !== null && !effortOptions.some(option => option.value === effort)
      ? [{ value: effort, label: modelEffortLabel(effort), disabled: true }]
      : []),
    ...effortOptions.map(({ value, label }) => {
      const display = label === value ? modelEffortLabel(value) : label;
      const supported = supportsEffort(value);
      return { value, label: display, disabled: busy || !connected || command.conflict || !supported };
    }),
  ];

  const footerCaveat = base.runtime === 'amp'
    ? '更换档位需要确认新建会话。'
    : runtime?.model_resume === 'preserve'
      ? PRESERVED_MODEL_HINT
      : pendingRestart
        ? '已更改的配置需重启会话后生效。'
        : '保存不会打断当前轮次。';

  if (combinationTarget && configApi && writer) return <ModelCombinationDialog api={api} configApi={configApi} projectId={projectId} instance={base} runtime={writer} selection={combinationTarget} progress={partialCombination?.selection.key === combinationTarget.key ? partialCombination.progress : undefined} connected={connected} command={command}
    onClose={progress => { if (!busy) { if (progress) setPartialCombination({ selection: combinationTarget, progress }); setCombinationTarget(null); channels.reload(); command.clear(); } }} onApply={item => choose(item.model, item, true)} onModelOnly={() => choose(combinationTarget.model, combination(combinationTarget.model, currentEffort))} onReview={review} onFailure={onFailure}/>;

  return <Modal title={`选择${term}`} onClose={onClose} closeDisabled={busy} className="choice-popover model-configuration-picker" anchor={anchor}>
    {base.runtime === 'amp' && <div className="choice-popover-status"><p className="choice-popover-line">{AMP_MODE_HINT}</p></div>}
    {manual ? <form className="model-custom-entry" onSubmit={submit} onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }}>
      <label htmlFor={`${groupId}-custom`}>{term} ID</label><input className="input" ref={customInput} id={`${groupId}-custom`} aria-label={`手动${term} ID`} value={customModel} onChange={event => setCustomModel(event.target.value)} onKeyDown={event => { composingKey(event, composing.current); }} maxLength={512} spellCheck={false} autoComplete="off" disabled={busy || !inputEnabled}/>
      <div className="model-custom-actions"><IconButton size="xs" label={`返回${term}列表`} icon={<ArrowLeft size={14}/>} disabled={busy} onClick={() => setManual(false)}/><Button type="submit" variant="primary" aria-label={`保存${term}配置`} busy={command.busy && pending === customDraft} disabled={!customDraft || blocked(customDraft) || (customDraft === currentModel && effort === currentEffort)}>使用此{term}</Button></div>
    </form> : showSearch ? <div className="choice-popover-search" onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }}>
      <Search size={14} aria-hidden/>
      <input ref={search} data-autofocus={inputEnabled || undefined} aria-label={`${term}名称`} aria-controls={listId} value={query} onChange={event => setQuery(event.target.value)} onKeyDown={searchKeyDown}
        maxLength={512} placeholder={inputEnabled ? base.runtime === 'amp' ? '搜索已配置档位…' : '搜索模型或渠道…' : (resolvedDefault ? `当前模型：${resolvedDefault}` : '当前沿用默认模型')} spellCheck={false} autoComplete="off" disabled={busy || !inputEnabled}/>
      {query && <IconButton size="xs" label="清除搜索" disabled={busy} onClick={() => { setQuery(''); search.current?.focus(); }} icon={<X size={14}/>}/>}
      <IconButton size="xs" label={origin === 'native' ? '刷新模型与思考选项' : '刷新渠道模型与思考选项'} icon={<RefreshCw size={14}/>} busy={refreshing} disabled={busy || !connected || refreshing} onClick={refreshChoices}/>
      {inputEnabled && <IconButton size="xs" label={`手动输入${term} ID`} icon={<SquarePen size={14}/>} disabled={busy} onClick={() => { setCustomModel(query); setManual(true); }}/>}
    </div> : null}
    {!manual && channelSources.length > 0 && <div className="model-source-bar">
      <div className="model-source-strip" role="group" aria-label="模型来源">
        <button type="button" className="model-source-pill" aria-pressed={origin === 'native'} disabled={busy} onClick={() => { setOrigin('native'); setQuery(''); }}>本机配置</button>
        {channelSources.map(channel => <button type="button" key={channel.id} className="model-source-pill" aria-pressed={origin === channel.id} disabled={busy} onClick={() => { setOrigin(channel.id); setQuery(''); }}>{channel.name}</button>)}
      </div>
    </div>}
    {!manual && <div className="choice-popover-body">
      <div ref={list} id={listId} role="listbox" aria-label={`${base.label}的${term}配置`} className="choice-popover-list" onKeyDown={event => navigateChoices(event, inputEnabled && showSearch ? search.current : null)}>
        <div role="group" aria-label="当前选择"><div className="choice-popover-group-label model-current-heading" id={groupId}><span>当前选择</span><strong>{base.label}</strong>{!showSearch && <span className="model-compact-actions"><IconButton size="xs" label={origin === 'native' ? '刷新模型与思考选项' : '刷新渠道模型与思考选项'} icon={<RefreshCw size={14}/>} busy={refreshing} disabled={busy || !connected || refreshing} onClick={refreshChoices}/>{inputEnabled && <IconButton size="xs" label={`手动输入${term} ID`} icon={<SquarePen size={14}/>} disabled={busy} onClick={() => { setCustomModel(query); setManual(true); }}/>}</span>}{onConfigureSource && <IconButton size="xs" label="更多设置" icon={<Settings2 size={14}/>} onClick={onConfigureSource} disabled={busy || !connected}/>}</div>{row(currentModel, currentModel ?? defaultDisplayLabel, currentModel === null && resolvedDefault ? '本机默认' : null, modelGlyph(currentModel ?? resolvedDefault, currentModel ? nativeLabels.get(currentModel) : defaultDisplayLabel), undefined, true)}</div>
        {preferredGroups.map(({ items, title }) => items.length > 0 && <div role="group" aria-label={title} key={title}><div className="choice-popover-group-label">{title}</div>{items.map(item => row(item.model, item.channelModel ?? item.model ?? defaultModel, combinationDetail(item), modelGlyph(item.channelModel ?? item.model ?? resolvedDefault, item.channelModel ?? item.model), item))}</div>)}
        {origin === 'native' && currentModel !== null && !preferredKeys.has(combination(null).key) && row(null, defaultDisplayLabel, resolvedDefault ? '本机默认' : null, modelGlyph(resolvedDefault, defaultDisplayLabel))}
        {remainingChannelModels.length > 0 && <div role="group" aria-label="渠道模型"><div className="choice-popover-group-label">渠道模型</div>{remainingChannelModels.map(({ channel, model }) => { const id = channelModelId(base.runtime, model.id); const item = modelCombination(base, id, channelSource(channel), effort, model.id); return row(id, model.label ?? model.id, model.id === (model.label ?? model.id) ? null : model.id, modelGlyph(model.id, model.label), item); })}</div>}
        {remaining.length > 0 && <div role="group" aria-labelledby={configuredId}><div className="choice-popover-group-label" id={configuredId}><span>原生模型</span></div>
          {remaining.map(model => { const others = users(model); const native = catalog.items.find(item => item.id === model); return row(model, native?.label ?? model, native?.source === 'native_cache' ? '原生缓存' : others.length ? `${others.join('、')} 在用` : null, modelGlyph(model, native?.label)); })}
        </div>}
      </div>
      {draft && !matches.length && !channelModels.length && !favoriteItems.length && !recentItems.length && <p className="choice-popover-empty">没有匹配的已配置{term}。</p>}
    </div>}
    <div className="model-effort-fact">
      <div className="model-effort-heading">
        <EffortGlyph value={effort ?? nativeThinking ?? 'native'}/>
        <span>思考深度</span>
        {effortOptions.length === 0 && currentEffort === null && <strong>{inheritLabel}</strong>}
      </div>
      {(effortOptions.length > 0 || currentEffort !== null) && <div className="model-effort-track" role="group" aria-label="思考深度">
        {effortPills.map(pill => {
          const active = effort === pill.value;
          const saving = command.busy && pending === currentModel && pendingEffort === pill.value;
          return <button
            type="button"
            key={pill.value === null ? 'inherit' : pill.value}
            className={`model-effort-pill${active ? ' selected' : ''}`}
            aria-pressed={active}
            aria-busy={saving || undefined}
            title={pill.title}
            disabled={pill.disabled}
            onClick={() => chooseEffort(pill.value)}
          >
            {saving && <LoaderCircle size={12} className="spin" aria-hidden/>}
            <span>{pill.label}</span>
          </button>;
        })}
      </div>}
      {effortStatus && <small>{effortStatus}</small>}
    </div>
    <div className="choice-popover-status" aria-live="polite">
      {partialCombination && <p className="choice-popover-line warning"><span>渠道“{partialCombination.progress.prepared.channel.name}”已写入，模型 {partialCombination.selection.model ?? defaultModel} 尚未保存。</span><TextButton disabled={!connected || busy} onClick={() => setCombinationTarget(partialCombination.selection)}>继续完成组合</TextButton></p>}
      {origin !== 'native' && channels.loading && <p className="choice-popover-line" role="status"><LoaderCircle size={14} className="spin" aria-hidden/>正在读取渠道模型…</p>}
      {channels.error && <><p className="choice-popover-line error" role="alert"><TriangleAlert size={14} aria-hidden/><span>渠道没有载入，请重试。</span><IconButton size="xs" label="重新读取渠道" icon={<RefreshCw size={14}/>} busy={channels.loading} disabled={!connected || channels.loading || busy} onClick={channels.reload}/></p><ErrorDetail text={channels.error}/></>}
      {noModelSelection && <p className="choice-popover-line warning"><Lock size={14} aria-hidden/><span>{NO_MODEL_SELECTION}</span></p>}
      {origin === 'native' && catalog.loading && !catalog.value && <p className="choice-popover-line" role="status"><LoaderCircle size={14} className="spin" aria-hidden/>正在读取原生模型…</p>}
      {origin === 'native' && catalog.error && <><p className="choice-popover-line error" role="alert"><TriangleAlert size={14} aria-hidden/><span>{term}列表没有载入，请重试。</span><IconButton size="xs" label="重新读取原生模型" icon={<RefreshCw size={14}/>} busy={catalog.loading} disabled={catalog.loading || busy || !connected} onClick={catalog.reload}/></p><ErrorDetail text={catalog.error}/></>}
      {origin === 'native' && catalog.value?.notices.map(notice => <p className="choice-popover-line warning" key={notice}>{notice}</p>)}
      {command.busy && <p className="choice-popover-line" role="status"><LoaderCircle size={14} className="spin" aria-hidden/>正在保存{term}配置…</p>}
      <CommandNotice command={command} connected={connected} onReview={review}/>
    </div>
    {footerCaveat && <footer className="choice-popover-footer quiet"><Info size={12} aria-hidden/><span>{footerCaveat}</span></footer>}
  </Modal>;
}

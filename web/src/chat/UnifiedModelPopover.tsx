import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from 'react';
import { createPortal } from 'react-dom';
import {
  Check,
  ChevronDown,
  ChevronRight,
  CopyPlus,
  Download,
  Info,
  LoaderCircle,
  Lock,
  Plus,
  RefreshCw,
  Search,
  Settings2,
  Star,
  TriangleAlert,
  Users,
  Workflow,
  X,
} from 'lucide-react';
import { ApiError, asApiError, newId, type ApiClient } from '../api';
import type { AgentConfigApi } from '../settings/api';
import type { ChannelModel, ChannelView } from '../settings/types';
import { Button, ErrorDetail, IconButton, Modal, publishToast } from '../ui';
import AgentAvatar, { agentBrand } from './AgentAvatar';
import ModelBrandIcon, { resolveModelBrand } from './ModelBrandIcon';
import CommandNotice from './CommandNotice';
import { configuredModelChoices } from './ChatModelPicker';
import { composingKey, type ReadyRuntimeOption } from './ComposerSelectors';
import { FastBolt } from './EffortGlyph';
import {
  buildEffortChoices,
  computeEffortAvailability,
  effortOptionsForModel,
  effortVisualTier,
  formatEffortDisplay,
  metadataForModel,
  reasoningForModel,
} from './effortHelpers';
import {
  controlsForModel,
  effectiveFastMode,
  effectiveServiceTier,
  effectiveUltracode,
  hasRuntimeControls,
  serviceTierDisplayLabel,
  serviceTierSpeedKind,
  type RuntimeControlPatch,
} from './runtimeControls';
import { AVAILABILITY, instanceRuntimeLabel, isNativeRuntime, PRESERVED_MODEL_HINT } from './labels';
import { channelModelId, channelSource, configuredChannelModels, modelWriter, sourceChannel, useModelChannels } from './modelChannels';
import ModelCombinationDialog, { type ModelCombinationProgress } from './ModelCombinationDialog';
import {
  modelCombination,
  modelCombinationEffort,
  modelSource,
  modelSourceLabel,
  shortModelName,
  useModelPreferences,
  type ModelCombination,
  type ModelSource,
} from './modelPreferences';
import {
  useNativeModels,
  type NativeModelCatalog,
  type NativeModelControls,
  type NativeModelMetadata,
} from './nativeModels';
import { AMP_MODE_HINT, modelDefault, modelTerm, runtimeAllowsModel } from './runtimeModel';
import type { AgentInstance, InstanceWrite, ProjectSnapshot, RuntimeOption } from './types';
import { useCommand, useLatest } from './useCommand';
import { useDefaultSource } from './defaultSource';
import { retryOnceOnInstanceConflict, retryOnceOnProjectConflict } from './versionRetry';

export type UnifiedModelPopoverProps = {
  api: ApiClient;
  configApi?: AgentConfigApi;
  project: ProjectSnapshot;
  instances: AgentInstance[];
  runtimeOptions?: readonly RuntimeOption[];
  readyRuntimes?: readonly ReadyRuntimeOption[];
  connected: boolean;
  anchor?: HTMLElement | null;
  initialFocus?: 'agent' | 'model';
  source?: ModelSource;
  sessionActive?: boolean;
  pendingRestart?: boolean;
  executorCount?: number;
  onClose: () => void;
  onCoordinatorSaved: (project: ProjectSnapshot) => void;
  onModelSaved: (instance: AgentInstance) => void;
  onControlsSaved?: (instance: AgentInstance) => void;
  onQuickAddRuntime?: (runtime: string) => void;
  onOpenInstallGuide?: (runtime: string) => void;
  onCreateInstance: () => void;
  onConfigureInstance: (instanceId: string) => void;
  onConfigureSource?: (instanceId: string) => void;
  onManageTeam: () => void;
  onRefresh: () => Promise<void>;
  onFailure: (error: ApiError) => void;
  /** Optional barrier registered by the parent chat so rapid Send waits for in-flight model/agent switches. */
  trackSettingsCommit?: <T>(task: () => Promise<T>) => Promise<T>;
};

type PendingOverride = {
  instanceId: string;
  model: string | null;
  effort: string | null;
  combination: ModelCombination;
};

type PendingChannelOverride = {
  instanceId: string;
  combination: ModelCombination;
};

const FAVORITES_TARGET = '__favorites__';

const POPULAR_RUNTIME_ORDER = [
  'claude',
  'codex',
  'opencode',
  'pi',
  'kimi',
  'gemini',
  'qwen',
  'copilot',
  'amp',
  'droid',
];

function unavailableInstance(instance: AgentInstance): boolean {
  return instance.availability === 'missing' || instance.availability === 'unsupported';
}

function compactMetadataTag(metadata?: NativeModelMetadata): string | null {
  if (!metadata) return null;
  const parts: string[] = [];
  if (metadata.context_tokens !== undefined) {
    const value = metadata.context_tokens;
    parts.push(
      value < 1000
        ? `${value}`
        : value >= 1_000_000
          ? `${Number((value / 1_000_000).toFixed(1))}M`
          : `${Number((value / 1000).toFixed(0))}K`,
    );
  }
  if (metadata.reasoning === false) parts.push('无推理');
  return parts.length ? parts.join(' · ') : null;
}

/** Moves focus among `selector` matches inside `root`; returns false when the key is not a list key. */
function moveFocus(event: KeyboardEvent<HTMLElement>, root: HTMLElement | null, selector: string, onTopUp?: () => void) {
  if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return false;
  const items = Array.from(root?.querySelectorAll<HTMLElement>(selector) ?? []);
  if (!items.length) return false;
  const index = items.indexOf(event.target as HTMLElement);
  if (index < 0) return false;
  event.preventDefault();
  if (event.key === 'ArrowUp' && index === 0 && onTopUp) {
    onTopUp();
    return true;
  }
  const next = event.key === 'Home'
    ? 0
    : event.key === 'End'
      ? items.length - 1
      : (index + (event.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length;
  items[next].focus();
  return true;
}

type RowSpec = {
  key: string;
  brandModel: string | null;
  label: string;
  sub: string | null;
  meta: string | null;
  title: string;
  sourceTag: string;
  isChannel: boolean;
  isDefault?: boolean;
  active: boolean;
  savedOnOther: boolean;
  disabled: boolean;
  saving: boolean;
  locked: boolean;
  combo: ModelCombination;
  favorite: boolean;
  runtimeForAvatar?: string;
  apply: () => void;
  clone?: () => void;
  cloning?: boolean;
};

type TraitsColumnProps = {
  instance: AgentInstance | null;
  modelLabel: string;
  modelTitle: string;
  origin: 'native' | string;
  effectiveEffort: string | null;
  effortState: ReturnType<typeof computeEffortAvailability>;
  effortChoices: ReturnType<typeof buildEffortChoices>;
  effortRowDisabled: boolean;
  catalogLoading: boolean;
  connected: boolean;
  busy: boolean;
  locked: boolean;
  commandConflict: boolean;
  targetControls: NativeModelControls | undefined;
  traitsRef: RefObject<HTMLDivElement | null>;
  onFocusModels: () => void;
  onSelectEffort: (value: string | null) => void;
  onRetryCatalog: () => void;
  onChangeControls: (patch: RuntimeControlPatch) => void;
};

/**
 * Right column: T3 Code-style vertical Thinking checklist paired with a quiet model label header,
 * plus Speed / Fast Mode / Ultracode controls strictly when supported by the runtime/model catalog.
 */
function TraitsColumn({
  instance,
  modelLabel,
  modelTitle,
  origin,
  effectiveEffort,
  effortState,
  effortChoices,
  effortRowDisabled,
  catalogLoading,
  connected,
  busy,
  locked,
  commandConflict,
  targetControls,
  traitsRef,
  onFocusModels,
  onSelectEffort,
  onRetryCatalog,
  onChangeControls,
}: TraitsColumnProps) {
  const showControls = hasRuntimeControls(targetControls);
  const serviceTiers = targetControls?.service_tiers ?? [];
  const activeServiceTier = instance ? effectiveServiceTier(instance, targetControls) : null;
  const fastModeActive = instance ? effectiveFastMode(instance, targetControls) : false;
  const ultracodeActive = instance ? effectiveUltracode(instance, targetControls) : false;
  const controlsDisabled = busy || locked || !connected || commandConflict;

  function handleTraitsKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const target = event.target as HTMLElement | null;
    if (event.key === 'ArrowLeft' && target?.dataset.umpTraitChoice === 'true') {
      event.preventDefault();
      onFocusModels();
      return;
    }
    moveFocus(event, traitsRef.current, '[data-ump-trait-choice="true"]:not(:disabled)');
  }

  return (
    <section
      ref={traitsRef}
      className="ump-col ump-traits-col"
      aria-label={instance ? `${instance.label} 思考深度与速度` : '思考深度与速度'}
      onKeyDown={handleTraitsKeyDown}
    >
      <header className="ump-traits-head">
        <span className="ump-traits-title">思考深度</span>
        {modelLabel && (
          <span className="ump-traits-model" title={modelTitle}>
            {modelLabel}
          </span>
        )}
      </header>

      <div className="ump-traits-body">
        {!instance ? (
          <div className="ump-traits-status is-muted">
            <Info size={12} aria-hidden="true"/>
            <span>选择可用的 Agent 后可调整思考深度</span>
          </div>
        ) : effortState.kind === 'options' ? (
          <div className="ump-traits-list" role="radiogroup" aria-label={`${instance.label} 思考深度`}>
            {effortChoices.map(choice => {
              const rowDisabled = effortRowDisabled || Boolean(choice.readOnly);
              return (
                <button
                  key={choice.value ?? '__default__'}
                  type="button"
                  role="radio"
                  aria-checked={choice.active}
                  aria-disabled={rowDisabled || undefined}
                  data-ump-trait-choice="true"
                  data-effort-tier={effortVisualTier(choice.value)}
                  className={`ump-trait-row${choice.active ? ' is-active' : ''}`}
                  disabled={rowDisabled}
                  onClick={() => {
                    if (rowDisabled) return;
                    onSelectEffort(choice.value);
                  }}
                >
                  <span className="ump-trait-label">{choice.fullLabel}</span>
                  {choice.isDefault && !choice.active && <small className="ump-trait-hint">默认</small>}
                  {choice.readOnly && <small className="ump-trait-hint">已保存</small>}
                  {choice.active && <Check size={14} className="ump-trait-check" aria-hidden="true"/>}
                </button>
              );
            })}
          </div>
        ) : origin !== 'native' && effortState.kind === 'pending' && !catalogLoading ? (
          <div className="ump-traits-status is-muted">
            <Info size={12} aria-hidden="true"/>
            <span>沿用当前思考深度（{effectiveEffort ? formatEffortDisplay(effectiveEffort) : '默认'}）</span>
          </div>
        ) : (
          <div className={`ump-traits-status is-${effortState.kind}`} role="status">
            {effortState.kind === 'pending' && catalogLoading
              ? <LoaderCircle size={12} className="spin" aria-hidden="true"/>
              : <Info size={12} aria-hidden="true"/>}
            <span>{effortState.text}</span>
            {effortState.kind === 'pending' && effortState.retry && (
              <IconButton
                size="xs"
                label="重试"
                title="重新读取思考深度"
                disabled={!connected || catalogLoading || locked}
                icon={<RefreshCw size={13} strokeWidth={1.75} className={catalogLoading ? 'spin' : undefined} aria-hidden="true"/>}
                onClick={onRetryCatalog}
              />
            )}
          </div>
        )}

        {instance && showControls && targetControls && (
          <div className="ump-traits-extras">
            {serviceTiers.length > 0 && (
              <>
                <div className="ump-traits-subhead">速度</div>
                <div className="ump-traits-list" role="radiogroup" aria-label="速度">
                  {serviceTiers.map(option => {
                    const active = activeServiceTier === option.value;
                    const speedKind = serviceTierSpeedKind(option.value);
                    const label = serviceTierDisplayLabel(option.value, serviceTiers);
                    return (
                      <button
                        key={option.value}
                        type="button"
                        role="radio"
                        aria-checked={active}
                        data-checked={active ? 'true' : undefined}
                        data-speed={speedKind ?? undefined}
                        data-ump-trait-choice="true"
                        className={`ump-trait-row${active ? ' is-active' : ''}`}
                        disabled={controlsDisabled}
                        onClick={() => {
                          if (controlsDisabled || active) return;
                          onChangeControls({ service_tier: option.value });
                        }}
                      >
                        <span className="ump-trait-toggle-lead">
                          {speedKind && <FastBolt ultra={speedKind === 'ultrafast'}/>}
                          <span className="ump-trait-label">{label}</span>
                        </span>
                        {active && <Check size={14} className="ump-trait-check" aria-hidden="true"/>}
                      </button>
                    );
                  })}
                </div>
              </>
            )}

            {(targetControls.fast_mode_supported || targetControls.ultracode_supported) && (
              <div className="ump-traits-list">
                {targetControls.fast_mode_supported && (
                  <button
                    type="button"
                    role="switch"
                    aria-checked={fastModeActive}
                    data-checked={fastModeActive ? 'true' : undefined}
                    data-ump-trait-choice="true"
                    className={`ump-trait-row ump-trait-toggle${fastModeActive ? ' is-active' : ''}`}
                    disabled={controlsDisabled}
                    onClick={() => {
                      if (controlsDisabled) return;
                      onChangeControls({ fast_mode: !fastModeActive });
                    }}
                  >
                    <span className="ump-trait-toggle-lead">
                      <FastBolt/>
                      <span className="ump-trait-label">快速模式</span>
                    </span>
                    <span className="ump-switch" data-checked={fastModeActive ? 'true' : undefined} aria-hidden="true">
                      <span className="ump-switch-thumb"/>
                    </span>
                  </button>
                )}

                {targetControls.ultracode_supported && (
                  <button
                    type="button"
                    role="switch"
                    aria-checked={ultracodeActive}
                    data-checked={ultracodeActive ? 'true' : undefined}
                    data-ump-trait-choice="true"
                    className={`ump-trait-row ump-trait-toggle${ultracodeActive ? ' is-active' : ''}`}
                    disabled={controlsDisabled}
                    onClick={() => {
                      if (controlsDisabled) return;
                      onChangeControls({ ultracode: !ultracodeActive });
                    }}
                  >
                    <span className="ump-trait-toggle-lead">
                      <Workflow size={14} aria-hidden="true"/>
                      <span className="ump-trait-label">Ultracode</span>
                    </span>
                    <span className="ump-switch" data-checked={ultracodeActive ? 'true' : undefined} aria-hidden="true">
                      <span className="ump-switch-thumb"/>
                    </span>
                  </button>
                )}
              </div>
            )}
          </div>
        )}
      </div>
    </section>
  );
}

type RuntimePanesProps = {
  api: ApiClient;
  projectId: string;
  instance: AgentInstance;
  allInstances: AgentInstance[];
  isCurrent: boolean;
  connected: boolean;
  modelQuery: string;
  onModelQueryChange: (value: string) => void;
  autofocusSearch: boolean;
  channels: ChannelView[];
  channelsLoading: boolean;
  channelsError: string;
  onReloadChannels: () => void;
  source?: ModelSource;
  busy: boolean;
  locked: boolean;
  commandConflict: boolean;
  pendingTargetKey: string | null;
  refreshNonce: number;
  listId: string;
  listRef: RefObject<HTMLDivElement | null>;
  modelSearchRef: RefObject<HTMLInputElement | null>;
  traitsRef: RefObject<HTMLDivElement | null>;
  onFocusRail: () => void;
  onSelectModel: (instance: AgentInstance, model: string | null, effort: string | null, combination: ModelCombination) => void;
  onCloneModel: (instance: AgentInstance, model: string, effort: string | null, combination: ModelCombination) => void;
  onSelectChannelCombination: (instance: AgentInstance, combination: ModelCombination) => void;
  onChangeControls: (instance: AgentInstance, patch: RuntimeControlPatch) => void;
  onFailure: (error: ApiError) => void;
};

/**
 * Center (Models) + Right (Thinking / Traits) panes for a concrete browsed Agent instance.
 * Shares a single `useNativeModels` call so catalog data is fetched once per instance.
 */
function RuntimePanes({
  api,
  projectId,
  instance,
  allInstances,
  isCurrent,
  connected,
  modelQuery,
  onModelQueryChange,
  autofocusSearch,
  channels,
  channelsLoading,
  channelsError,
  onReloadChannels,
  source,
  busy,
  locked,
  commandConflict,
  pendingTargetKey,
  refreshNonce,
  listId,
  listRef,
  modelSearchRef,
  traitsRef,
  onFocusRail,
  onSelectModel,
  onCloneModel,
  onSelectChannelCombination,
  onChangeControls,
  onFailure,
}: RuntimePanesProps) {
  const catalog = useNativeModels(api, projectId, instance.runtime, connected, onFailure, instance);
  const preferences = useModelPreferences();
  const [origin, setOrigin] = useState<'native' | string>('native');
  const modelComposing = useRef(false);
  const reloadCatalog = useLatest(catalog.reload);

  const runtime = catalog.runtime;
  const term = modelTerm(instance.runtime);
  const modelAllowed = runtimeAllowsModel(runtime, isNativeRuntime(instance.runtime));
  const noModelSelection = !modelAllowed && !(catalog.loading && !runtime);
  const currentModel = instance.model ?? null;
  const currentEffort = instance.reasoning_effort ?? null;
  const recordedSource = isCurrent ? (source ?? modelSource(instance)) : modelSource(instance);
  const writer = modelWriter(instance.runtime);
  const resolvedNativeDefault = catalog.value?.native_models?.current?.trim() || catalog.value?.default_model?.trim() || instance.configured_model?.trim() || null;

  const availableChannelModels = useMemo(
    () => configuredChannelModels(instance.runtime, channels),
    [instance.runtime, channels],
  );
  const channelSources = useMemo(
    () => (writer ? channels.filter(channel => availableChannelModels.some(item => item.channel.id === channel.id)) : []),
    [writer, channels, availableChannelModels],
  );

  useEffect(() => {
    if (origin !== 'native' && !channelSources.some(channel => channel.id === origin)) {
      setOrigin('native');
    }
  }, [origin, channelSources]);

  useEffect(() => {
    if (refreshNonce > 0) reloadCatalog.current();
  }, [refreshNonce, reloadCatalog]);

  const recordedChannelId = sourceChannel(recordedSource)?.id ?? null;
  const activeChannelModel = useMemo<ChannelModel | undefined>(() => {
    const targetId = currentModel ?? resolvedNativeDefault;
    if (origin !== 'native') {
      const inOrigin = availableChannelModels.find(
        ({ channel, model }) =>
          channel.id === origin
          && targetId !== null
          && (model.id === targetId || channelModelId(instance.runtime, model.id) === targetId),
      );
      if (inOrigin) return inOrigin.model;
      const originDefault = availableChannelModels.find(
        ({ channel, model }) => channel.id === origin && channel.default_model === model.id,
      );
      return originDefault?.model ?? availableChannelModels.find(({ channel }) => channel.id === origin)?.model;
    }
    if (recordedChannelId && targetId) {
      const matchedRecorded = availableChannelModels.find(
        ({ channel, model }) =>
          channel.id === recordedChannelId
          && (model.id === targetId || channelModelId(instance.runtime, model.id) === targetId),
      );
      if (matchedRecorded) return matchedRecorded.model;
    }
    if (targetId) {
      const matchedAny = availableChannelModels.find(
        ({ model }) => model.id === targetId || channelModelId(instance.runtime, model.id) === targetId,
      );
      if (matchedAny) return matchedAny.model;
    }
    return undefined;
  }, [origin, availableChannelModels, currentModel, resolvedNativeDefault, instance.runtime, recordedChannelId]);

  function reasoningFor(model: string | null, channelModel?: ChannelModel) {
    return reasoningForModel(catalog.value, catalog.items, currentModel, resolvedNativeDefault, model, channelModel);
  }

  function metadataFor(model: string | null) {
    return metadataForModel(catalog.items, recordedSource, resolvedNativeDefault, model);
  }

  function optionsFor(model: string | null, channelModel?: ChannelModel) {
    return effortOptionsForModel(catalog.value, catalog.items, runtime, currentModel, resolvedNativeDefault, model, channelModel);
  }

  function effortAvailability(model: string | null, channelModel?: ChannelModel) {
    return computeEffortAvailability({
      catalogValue: catalog.value,
      catalogItems: catalog.items,
      catalogLoading: catalog.loading,
      catalogError: catalog.error,
      runtime,
      recordedSource,
      currentModel,
      resolvedNativeDefault,
      model,
      channelModel,
    });
  }

  function suggestedEffort(model: string | null, selected = currentEffort) {
    const known = reasoningFor(model);
    return model !== currentModel && selected !== null && known && !known.options.some(option => option.value === selected)
      ? null
      : selected;
  }

  function makeCombination(model: string | null, effort = suggestedEffort(model)) {
    return modelCombination(instance, model, recordedSource, effort);
  }

  const trimmedQuery = modelQuery.trim();
  const needle = trimmedQuery.toLocaleLowerCase();
  const nativeLabels = useMemo(() => new Map(catalog.items.map(item => [item.id, item.label])), [catalog.items]);
  const favoriteCustomModels = useMemo(
    () => preferences.favorites
      .filter(item => item.runtime === instance.runtime && !sourceChannel(item.source) && item.model)
      .map(item => item.model as string),
    [preferences.favorites, instance.runtime],
  );
  const allChoices = useMemo(
    () => [
      ...new Set([
        ...(resolvedNativeDefault ? [resolvedNativeDefault] : []),
        ...catalog.items.map(item => item.id),
        ...configuredModelChoices(instance, allInstances),
        ...favoriteCustomModels,
      ]),
    ],
    [resolvedNativeDefault, catalog.items, instance, allInstances, favoriteCustomModels],
  );
  const matchingNativeModels = useMemo(
    () => allChoices.filter(model => !needle || `${model} ${nativeLabels.get(model) ?? ''}`.toLocaleLowerCase().includes(needle)),
    [allChoices, nativeLabels, needle],
  );
  const duplicateShortNames = useMemo(() => {
    const buckets = new Map<string, Set<string>>();
    for (const model of allChoices) {
      const name = shortModelName(model);
      buckets.set(name, (buckets.get(name) ?? new Set()).add(model));
    }
    return buckets;
  }, [allChoices]);

  const defaultFallbackLabel = modelDefault(instance.runtime);
  const defaultFallbackMatches = !resolvedNativeDefault && (!needle || `${defaultFallbackLabel} default`.toLocaleLowerCase().includes(needle));
  const channelModels = origin !== 'native'
    ? availableChannelModels.filter(
      ({ channel, model }) =>
        channel.id === origin
        && (!needle || `${model.id} ${model.label ?? ''} ${channel.name}`.toLocaleLowerCase().includes(needle)),
    )
    : [];

  function rowBlocked(model: string | null): boolean {
    if (locked || busy) return true;
    const isSameState = isCurrent && model === currentModel;
    if (isSameState) return false;
    if (!connected || commandConflict) return true;
    if (model !== null && model !== currentModel && !modelAllowed) return true;
    return false;
  }

  function nativeRow(model: string | null): RowSpec {
    const key = `${instance.instance_id}:native:${model ?? '__default__'}`;
    const isDefaultModel = Boolean(resolvedNativeDefault && model === resolvedNativeDefault);
    const modelToSave = model === null
      ? null
      : isDefaultModel
        ? (currentModel === resolvedNativeDefault ? resolvedNativeDefault : null)
        : model;
    const effort = suggestedEffort(modelToSave);
    const combo = makeCombination(modelToSave, effort);
    const metadata = metadataFor(model);
    const displayName = model ? (nativeLabels.get(model) || shortModelName(model)) : defaultFallbackLabel;
    const duplicateShort = !!model && (duplicateShortNames.get(shortModelName(model))?.size ?? 0) > 1;
    const active = isCurrent && (model === null ? currentModel === null : (currentModel === model || (isDefaultModel && currentModel === null)));
    const savedOnOther = !isCurrent && (model === null ? currentModel === null : (currentModel === model || (isDefaultModel && currentModel === null)));
    const brandModel = model
      ? (resolveModelBrand(model) ? model : (nativeLabels.get(model) ?? model))
      : resolvedNativeDefault;
    return {
      key,
      brandModel,
      label: displayName,
      isDefault: isDefaultModel || model === null,
      sub: model === null
        ? null
        : duplicateShort
          ? model
          : savedOnOther
            ? '已保存'
            : null,
      meta: compactMetadataTag(metadata),
      title: model ?? defaultFallbackLabel,
      sourceTag: '本机配置',
      isChannel: false,
      active,
      savedOnOther,
      disabled: rowBlocked(modelToSave),
      saving: pendingTargetKey === key,
      locked: modelToSave !== null && noModelSelection,
      combo,
      favorite: preferences.favorites.some(item => item.key === combo.key),
      apply: () => onSelectModel(instance, modelToSave, effort, combo),
      ...(model !== null && !active && modelAllowed && !noModelSelection
        ? {
          clone: () => onCloneModel(instance, model, effort, combo),
          cloning: pendingTargetKey === `clone:${instance.instance_id}:${model}`,
        }
        : {}),
    };
  }

  function channelRow(channel: ChannelView, model: { id: string; label?: string | null }): RowSpec {
    const id = channelModelId(instance.runtime, model.id);
    const item = modelCombination(instance, id, channelSource(channel), currentEffort, model.id);
    const key = `${instance.instance_id}:channel:${channel.id}:${model.id}`;
    const label = model.label ?? shortModelName(model.id);
    const brandModel = resolveModelBrand(model.id) ? model.id : (model.label ?? model.id);
    return {
      key,
      brandModel,
      label,
      sub: label !== model.id ? model.id : null,
      meta: null,
      title: model.id,
      sourceTag: channel.name,
      isChannel: true,
      active: false,
      savedOnOther: false,
      disabled: locked || busy || !connected || commandConflict,
      saving: false,
      locked: false,
      combo: item,
      favorite: preferences.favorites.some(fav => fav.key === item.key),
      apply: () => onSelectChannelCombination(instance, item),
    };
  }

  const mainRows: RowSpec[] = origin === 'native'
    ? [...(defaultFallbackMatches ? [nativeRow(null)] : []), ...matchingNativeModels.map(model => nativeRow(model))]
    : channelModels.map(({ channel, model }) => channelRow(channel, model));

  const hasExactMatch = !needle
    || (defaultFallbackMatches && (needle === 'default' || needle === defaultFallbackLabel.toLocaleLowerCase()))
    || allChoices.some(model => {
      const lower = model.toLocaleLowerCase();
      const labelLower = (nativeLabels.get(model) ?? shortModelName(model)).toLocaleLowerCase();
      return lower === needle || labelLower === needle;
    });
  const showCustomModelOption = Boolean(trimmedQuery && origin === 'native' && modelAllowed && !hasExactMatch);
  const customOptionDisabled = rowBlocked(trimmedQuery);

  const effortTargetModel = currentModel;
  const resolvedDefaultEffort = activeChannelModel?.default_effort?.trim()
    || (effortTargetModel === currentModel ? catalog.value?.thinking?.current : null)
    || reasoningFor(effortTargetModel, activeChannelModel)?.current
    || catalog.value?.default_thinking
    || null;
  const effectiveEffort = currentEffort ?? resolvedDefaultEffort;
  const effortState = effortAvailability(effortTargetModel, activeChannelModel);
  const effortChoices = effortState.kind === 'options'
    ? buildEffortChoices(optionsFor(effortTargetModel, activeChannelModel), currentEffort, resolvedDefaultEffort)
    : [];
  const effortTargetDisabled = rowBlocked(effortTargetModel);
  const targetControls = controlsForModel(
    catalog.value,
    catalog.items,
    currentModel,
    resolvedNativeDefault,
    effortTargetModel,
    activeChannelModel,
    instance.runtime,
  );
  const fallbackModelName = resolvedNativeDefault ? shortModelName(resolvedNativeDefault) : defaultFallbackLabel;
  const effortModelShort = effortTargetModel
    ? (nativeLabels.get(effortTargetModel) || shortModelName(effortTargetModel))
    : fallbackModelName;
  const effortModelTitle = effortTargetModel ?? fallbackModelName;

  function applyCustomModel() {
    if (!trimmedQuery || customOptionDisabled) return;
    const effort = suggestedEffort(trimmedQuery);
    onSelectModel(instance, trimmedQuery, effort, makeCombination(trimmedQuery, effort));
  }

  function focusTraits() {
    const first = traitsRef.current?.querySelector<HTMLElement>('[data-ump-trait-choice="true"][aria-checked="true"]:not(:disabled)')
      ?? traitsRef.current?.querySelector<HTMLElement>('[data-ump-trait-choice="true"]:not(:disabled)');
    first?.focus();
    return Boolean(first);
  }

  function focusActiveOrFirstModel() {
    const items = Array.from(listRef.current?.querySelectorAll<HTMLElement>('[data-ump-model-choice="true"]:not(:disabled):not([aria-disabled="true"])') ?? []);
    (items.find(el => el.getAttribute('aria-selected') === 'true') ?? items[0])?.focus();
  }

  function handleModelSearchKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (composingKey(event, modelComposing.current)) return;
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      const first = listRef.current?.querySelector<HTMLElement>('[data-ump-model-choice="true"]:not(:disabled):not([aria-disabled="true"])')
        ?? listRef.current?.querySelector<HTMLElement>('[data-ump-model-choice="true"]');
      first?.focus();
      return;
    }
    if (event.key === 'ArrowRight' && event.currentTarget.selectionStart === event.currentTarget.value.length) {
      if (focusTraits()) event.preventDefault();
      return;
    }
    if (event.key === 'ArrowLeft' && event.currentTarget.selectionStart === 0) {
      event.preventDefault();
      onFocusRail();
      return;
    }
    if (event.key === 'Enter' && trimmedQuery) {
      event.preventDefault();
      const firstMatch = listRef.current?.querySelector<HTMLElement>('[data-ump-model-choice="true"]:not(:disabled):not([aria-disabled="true"])');
      if (firstMatch) firstMatch.click();
      else if (showCustomModelOption) applyCustomModel();
    }
  }

  function handleListKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const target = event.target as HTMLElement | null;
    if (target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA')) return;
    if (event.key === 'ArrowRight' && target?.dataset.umpModelChoice === 'true') {
      if (focusTraits()) event.preventDefault();
      return;
    }
    if (event.key === 'ArrowLeft' && target?.dataset.umpModelChoice === 'true') {
      event.preventDefault();
      onFocusRail();
      return;
    }
    moveFocus(event, listRef.current, '[data-ump-model-choice="true"]', () => modelSearchRef.current?.focus());
  }

  const showEmpty = !mainRows.length && !showCustomModelOption && !(origin === 'native' ? catalog.loading : channelsLoading);
  const modelSearchId = `${listId}-model-search`;

  return (
    <>
      <section className="ump-col ump-models-col" aria-label={`${instance.label} 的${term}`}>
        <div
          className="ump-col-search ump-model-search"
          onCompositionStart={() => { modelComposing.current = true; }}
          onCompositionEnd={() => { modelComposing.current = false; }}
        >
          <Search size={14} aria-hidden="true"/>
          <label htmlFor={modelSearchId} className="sr-only">搜索{term}</label>
          <input
            ref={modelSearchRef}
            id={modelSearchId}
            data-autofocus={autofocusSearch ? true : undefined}
            type="search"
            value={modelQuery}
            placeholder={`搜索${term}…`}
            aria-controls={listId}
            autoComplete="off"
            spellCheck={false}
            disabled={locked}
            onChange={event => onModelQueryChange(event.target.value)}
            onKeyDown={handleModelSearchKeyDown}
          />
          {modelQuery && (
            <button
              type="button"
              className="ump-search-clear"
              aria-label={`清除${term}搜索`}
              disabled={locked}
              onClick={() => {
                onModelQueryChange('');
                modelSearchRef.current?.focus();
              }}
            >
              <X size={16} aria-hidden="true"/>
            </button>
          )}
        </div>

        {channelSources.length > 0 && (
          <div className="ump-source-bar">
            <div className="ump-source-strip" role="group" aria-label="模型来源">
              <button
                type="button"
                className="ump-source-pill"
                aria-pressed={origin === 'native'}
                disabled={busy || locked}
                onClick={() => setOrigin('native')}
              >
                本机配置
              </button>
              {channelSources.map(channel => (
                <button
                  key={channel.id}
                  type="button"
                  className="ump-source-pill"
                  aria-pressed={origin === channel.id}
                  disabled={busy || locked}
                  onClick={() => setOrigin(channel.id)}
                >
                  {channel.name}
                </button>
              ))}
            </div>
          </div>
        )}

        <div
          ref={listRef}
          id={listId}
          className="ump-models-list"
          role="listbox"
          aria-label={`${instance.label} 的${term}列表`}
          onKeyDown={handleListKeyDown}
        >
          {instance.runtime === 'amp' && <p className="ump-inline-note">{AMP_MODE_HINT}</p>}

          {mainRows.map(row => (
            <div
              key={row.key}
              className={[
                'ump-model-row-shell',
                row.active && 'is-active',
                row.disabled && 'is-disabled',
              ].filter(Boolean).join(' ')}
            >
              <button
                type="button"
                role="option"
                aria-selected={row.active}
                aria-disabled={row.disabled || undefined}
                aria-busy={row.saving || undefined}
                data-ump-row-key={row.key}
                data-ump-model-choice="true"
                className={`ump-model-row${row.active ? ' is-active' : ''}`}
                title={row.title}
                onClick={() => {
                  if (row.disabled) return;
                  row.apply();
                }}
              >
                <ModelBrandIcon model={row.brandModel} size={14} className="ump-model-brand"/>
                <span className="ump-model-copy">
                  <span className="ump-model-primary">
                    <span className="ump-model-name">{row.label}</span>
                    {row.isDefault && <small className="ump-model-badge">默认</small>}
                    {row.meta && <small className="ump-model-meta">{row.meta}</small>}
                  </span>
                  {row.sub && <span className="ump-model-sub">{row.sub}</span>}
                </span>
                {row.isChannel && <small className="ump-model-source">{row.sourceTag}</small>}
                {row.saving ? (
                  <LoaderCircle size={14} className="spin ump-model-mark" aria-hidden="true"/>
                ) : row.active ? (
                  <Check size={14} className="ump-model-mark" aria-hidden="true"/>
                ) : row.locked ? (
                  <Lock size={14} className="ump-model-mark is-muted" aria-hidden="true"/>
                ) : row.isChannel ? (
                  <ChevronRight size={14} className="ump-model-mark is-muted" aria-hidden="true"/>
                ) : null}
              </button>
              <span className="ump-model-trailing">
                {row.clone && (
                  <button
                    type="button"
                    className="ump-clone-btn"
                    aria-label={`用 ${row.label} 另建同款助手`}
                    title="用此模型另建同款助手（保留当前助手不变）"
                    disabled={busy || locked || !connected}
                    onClick={event => {
                      event.stopPropagation();
                      row.clone?.();
                    }}
                  >
                    {row.cloning
                      ? <LoaderCircle size={15} className="spin" aria-hidden="true"/>
                      : <CopyPlus size={15} aria-hidden="true"/>}
                  </button>
                )}
                <button
                  type="button"
                  className={`ump-star-btn${row.favorite ? ' is-favorited' : ''}`}
                  aria-label={`${row.favorite ? '取消收藏' : '收藏'} ${row.label}`}
                  aria-pressed={row.favorite}
                  title={row.favorite ? '取消收藏' : '收藏'}
                  disabled={busy || locked}
                  onClick={event => {
                    event.stopPropagation();
                    preferences.toggle(row.combo);
                  }}
                >
                  <Star size={16} fill={row.favorite ? 'currentColor' : 'none'} aria-hidden="true"/>
                </button>
              </span>
            </div>
          ))}

          {showCustomModelOption && (
            <button
              type="button"
              role="option"
              aria-selected={false}
              aria-disabled={customOptionDisabled || undefined}
              data-ump-model-choice="true"
              data-ump-custom-model="true"
              className="ump-custom-model-row"
              disabled={customOptionDisabled}
              onClick={applyCustomModel}
            >
              <Plus size={14} aria-hidden="true"/>
              <span>使用自定义{term}「<strong>{trimmedQuery}</strong>」</span>
            </button>
          )}

          {origin === 'native' && catalog.loading && !catalog.value && (
            <p className="ump-inline-note" role="status">
              <LoaderCircle size={12} className="spin" aria-hidden="true"/>
              <span>正在读取{term}列表…</span>
            </p>
          )}
          {origin === 'native' && catalog.error && (
            <div className="ump-inline-note is-error" role="alert">
              <TriangleAlert size={12} aria-hidden="true"/>
              <span>{term}列表没有载入，请重试。</span>
              <IconButton
                size="xs"
                label="重试"
                title={`重新读取${term}列表`}
                disabled={!connected || catalog.loading || locked}
                icon={<RefreshCw size={13} strokeWidth={1.75} className={catalog.loading ? 'spin' : undefined} aria-hidden="true"/>}
                onClick={catalog.reload}
              />
              <ErrorDetail text={catalog.error}/>
            </div>
          )}
          {origin !== 'native' && channelsLoading && (
            <p className="ump-inline-note" role="status">
              <LoaderCircle size={12} className="spin" aria-hidden="true"/>
              <span>正在读取渠道模型…</span>
            </p>
          )}
          {origin !== 'native' && channelsError && (
            <div className="ump-inline-note is-error" role="alert">
              <TriangleAlert size={12} aria-hidden="true"/>
              <span>渠道没有载入，请重试。</span>
              <IconButton
                size="xs"
                label="重试"
                title="重新读取渠道模型"
                disabled={!connected || channelsLoading || locked}
                icon={<RefreshCw size={13} strokeWidth={1.75} className={channelsLoading ? 'spin' : undefined} aria-hidden="true"/>}
                onClick={onReloadChannels}
              />
              <ErrorDetail text={channelsError}/>
            </div>
          )}
          {noModelSelection && (
            <p className="ump-inline-note is-warn">
              <Lock size={12} aria-hidden="true"/>
              <span>暂未接入此 Agent 的{term}切换，沿用默认配置。</span>
            </p>
          )}
          {origin === 'native' && catalog.value?.notices.map(notice => (
            <p className="ump-inline-note is-warn" key={notice}>{notice}</p>
          ))}
          {showEmpty && (
            <p className="ump-inline-note">没有匹配的{term}。</p>
          )}
          {runtime?.model_resume === 'preserve' && (
            <p className="ump-inline-note">{PRESERVED_MODEL_HINT}</p>
          )}
        </div>
      </section>

      <TraitsColumn
        instance={instance}
        modelLabel={effortModelShort}
        modelTitle={effortModelTitle}
        origin={origin}
        effectiveEffort={effectiveEffort}
        effortState={effortState}
        effortChoices={effortChoices}
        effortRowDisabled={effortTargetDisabled || !connected || commandConflict}
        catalogLoading={catalog.loading}
        connected={connected}
        busy={busy}
        locked={locked}
        commandConflict={commandConflict}
        targetControls={targetControls}
        traitsRef={traitsRef}
        onFocusModels={focusActiveOrFirstModel}
        onSelectEffort={value => {
          onSelectModel(instance, effortTargetModel, value, makeCombination(effortTargetModel, value));
        }}
        onRetryCatalog={catalog.reload}
        onChangeControls={patch => onChangeControls(instance, patch)}
      />
    </>
  );
}

type FavoritesPanesProps = {
  api: ApiClient;
  projectId: string;
  currentInstance?: AgentInstance;
  eligibleInstances: AgentInstance[];
  installedUnconfigured: ReadyRuntimeOption[];
  instanceBlocked: (instance: AgentInstance) => boolean;
  connected: boolean;
  modelQuery: string;
  onModelQueryChange: (value: string) => void;
  autofocusSearch: boolean;
  source?: ModelSource;
  busy: boolean;
  locked: boolean;
  commandConflict: boolean;
  pendingTargetKey: string | null;
  refreshNonce: number;
  listId: string;
  listRef: RefObject<HTMLDivElement | null>;
  modelSearchRef: RefObject<HTMLInputElement | null>;
  traitsRef: RefObject<HTMLDivElement | null>;
  onFocusRail: () => void;
  onSelectModel: (instance: AgentInstance, model: string | null, effort: string | null, combination: ModelCombination) => void;
  onSelectChannelCombination: (instance: AgentInstance, combination: ModelCombination) => void;
  onChangeControls: (instance: AgentInstance, patch: RuntimeControlPatch) => void;
  onQuickAddRuntime?: (runtime: string) => void;
  onClose: () => void;
  onFailure: (error: ApiError) => void;
};

/**
 * Center (cross-Agent ★ Favorites list with full-color brand icons) + Right (active Agent's Thinking / Traits).
 */
function FavoritesPanes({
  api,
  projectId,
  currentInstance,
  eligibleInstances,
  installedUnconfigured,
  instanceBlocked,
  connected,
  modelQuery,
  onModelQueryChange,
  autofocusSearch,
  source,
  busy,
  locked,
  commandConflict,
  pendingTargetKey,
  refreshNonce,
  listId,
  listRef,
  modelSearchRef,
  traitsRef,
  onFocusRail,
  onSelectModel,
  onSelectChannelCombination,
  onChangeControls,
  onQuickAddRuntime,
  onClose,
  onFailure,
}: FavoritesPanesProps) {
  const preferences = useModelPreferences();
  const favComposing = useRef(false);
  const catalog = useNativeModels(
    api,
    projectId,
    currentInstance?.runtime,
    connected && Boolean(currentInstance && !instanceBlocked(currentInstance)),
    onFailure,
    currentInstance,
  );
  const reloadCatalog = useLatest(catalog.reload);

  useEffect(() => {
    if (refreshNonce > 0 && currentInstance) reloadCatalog.current();
  }, [refreshNonce, reloadCatalog, currentInstance]);

  const resolveInstanceForFavorite = useCallback((item: ModelCombination): AgentInstance | undefined => {
    if (currentInstance && currentInstance.runtime === item.runtime && !instanceBlocked(currentInstance)) {
      return currentInstance;
    }
    return eligibleInstances.find(inst => inst.runtime === item.runtime && !instanceBlocked(inst))
      ?? eligibleInstances.find(inst => inst.runtime === item.runtime);
  }, [currentInstance, eligibleInstances, instanceBlocked]);

  const needle = modelQuery.trim().toLocaleLowerCase();
  const matchingFavorites = preferences.favorites.filter(item => {
    if (!needle) return true;
    const displayModel = item.channelModel ?? (item.model ? shortModelName(item.model) : '默认模型');
    const effort = modelCombinationEffort(item);
    return `${displayModel} ${item.model ?? ''} ${item.agentLabel} ${item.runtime} ${item.source.label} ${effort ?? ''}`
      .toLocaleLowerCase()
      .includes(needle);
  });

  const modelSearchId = `${listId}-fav-search`;

  // Right column drives Thinking & Traits for the active coordinator while browsing ★ Favorites.
  const activeRuntime = catalog.runtime;
  const currentModel = currentInstance?.model ?? null;
  const currentEffort = currentInstance?.reasoning_effort ?? null;
  const recordedSource = currentInstance ? (source ?? modelSource(currentInstance)) : undefined;
  const resolvedNativeDefault = catalog.value?.native_models?.current?.trim() || catalog.value?.default_model?.trim() || currentInstance?.configured_model?.trim() || null;
  const resolvedDefaultEffort = catalog.value?.thinking?.current
    ?? reasoningForModel(catalog.value, catalog.items, currentModel, resolvedNativeDefault, currentModel)?.current
    ?? catalog.value?.default_thinking
    ?? null;
  const effectiveEffort = currentEffort ?? resolvedDefaultEffort;
  const effortState = currentInstance && recordedSource
    ? computeEffortAvailability({
      catalogValue: catalog.value,
      catalogItems: catalog.items,
      catalogLoading: catalog.loading,
      catalogError: catalog.error,
      runtime: activeRuntime,
      recordedSource,
      currentModel,
      resolvedNativeDefault,
      model: currentModel,
    })
    : { kind: 'pending' as const, text: '选择可用的 Agent 后可调整思考深度' };
  const effortChoices = currentInstance && effortState.kind === 'options'
    ? buildEffortChoices(
      effortOptionsForModel(catalog.value, catalog.items, activeRuntime, currentModel, resolvedNativeDefault, currentModel),
      currentEffort,
      resolvedDefaultEffort,
    )
    : [];
  const targetControls = currentInstance
    ? controlsForModel(catalog.value, catalog.items, currentModel, resolvedNativeDefault, currentModel, undefined, currentInstance.runtime)
    : undefined;
  const activeFallbackName = resolvedNativeDefault ? shortModelName(resolvedNativeDefault) : modelDefault(currentInstance?.runtime);
  const activeModelShort = currentInstance
    ? (currentModel ? (catalog.items.find(i => i.id === currentModel)?.label || shortModelName(currentModel)) : activeFallbackName)
    : '';

  function focusTraits() {
    const first = traitsRef.current?.querySelector<HTMLElement>('[data-ump-trait-choice="true"][aria-checked="true"]:not(:disabled)')
      ?? traitsRef.current?.querySelector<HTMLElement>('[data-ump-trait-choice="true"]:not(:disabled)');
    first?.focus();
    return Boolean(first);
  }

  function focusActiveOrFirstRow() {
    const items = Array.from(listRef.current?.querySelectorAll<HTMLElement>('[data-ump-model-choice="true"]:not(:disabled):not([aria-disabled="true"])') ?? []);
    (items.find(el => el.getAttribute('aria-selected') === 'true') ?? items[0])?.focus();
  }

  function handleSearchKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (composingKey(event, favComposing.current)) return;
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      focusActiveOrFirstRow();
      return;
    }
    if (event.key === 'ArrowLeft' && event.currentTarget.selectionStart === 0) {
      event.preventDefault();
      onFocusRail();
      return;
    }
    if (event.key === 'Enter' && needle) {
      event.preventDefault();
      listRef.current?.querySelector<HTMLElement>('[data-ump-model-choice="true"]:not(:disabled):not([aria-disabled="true"])')?.click();
    }
  }

  function handleListKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const target = event.target as HTMLElement | null;
    if (target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA')) return;
    if (event.key === 'ArrowRight' && target?.dataset.umpModelChoice === 'true') {
      if (focusTraits()) event.preventDefault();
      return;
    }
    if (event.key === 'ArrowLeft' && target?.dataset.umpModelChoice === 'true') {
      event.preventDefault();
      onFocusRail();
      return;
    }
    moveFocus(event, listRef.current, '[data-ump-model-choice="true"]', () => modelSearchRef.current?.focus());
  }

  return (
    <>
      <section className="ump-col ump-models-col" aria-label="收藏的模型组合">
        <div
          className="ump-col-search ump-model-search"
          onCompositionStart={() => { favComposing.current = true; }}
          onCompositionEnd={() => { favComposing.current = false; }}
        >
          <Search size={14} aria-hidden="true"/>
          <label htmlFor={modelSearchId} className="sr-only">搜索收藏的模型</label>
          <input
            ref={modelSearchRef}
            id={modelSearchId}
            data-autofocus={autofocusSearch ? true : undefined}
            type="search"
            value={modelQuery}
            placeholder="搜索收藏的模型…"
            aria-controls={listId}
            autoComplete="off"
            spellCheck={false}
            disabled={locked}
            onChange={event => onModelQueryChange(event.target.value)}
            onKeyDown={handleSearchKeyDown}
          />
          {modelQuery && (
            <button
              type="button"
              className="ump-search-clear"
              aria-label="清除模型搜索"
              disabled={locked}
              onClick={() => {
                onModelQueryChange('');
                modelSearchRef.current?.focus();
              }}
            >
              <X size={16} aria-hidden="true"/>
            </button>
          )}
        </div>

        <div
          ref={listRef}
          id={listId}
          className="ump-models-list"
          role="listbox"
          aria-label="收藏的模型列表"
          onKeyDown={handleListKeyDown}
        >
          {matchingFavorites.map(item => {
            const targetInstance = resolveInstanceForFavorite(item);
            const canQuickAdd = !targetInstance && Boolean(onQuickAddRuntime && installedUnconfigured.some(r => r.runtime === item.runtime));
            const isChannelItem = Boolean(sourceChannel(item.source));
            const itemEffort = modelCombinationEffort(item);
            const displayLabel = item.channelModel ?? (item.model ? shortModelName(item.model) : '默认模型');
            const agentTitle = targetInstance?.label ?? item.agentLabel;
            const detailParts = [
              agentTitle,
              itemEffort ? formatEffortDisplay(itemEffort) : null,
              isChannelItem ? modelSourceLabel(item.source) : null,
            ].filter(Boolean);
            const isCurrentActive = Boolean(
              currentInstance
              && currentInstance.runtime === item.runtime
              && !isChannelItem
              && (currentInstance.model ?? null) === item.model
              && (currentInstance.reasoning_effort ?? null) === itemEffort,
            );
            const rowKey = targetInstance ? `${targetInstance.instance_id}:native:${item.model ?? '__default__'}` : '';
            const disabled = locked || busy || (!targetInstance && !canQuickAdd) || (!isCurrentActive && (!connected || commandConflict));
            const favoriteModelId = item.channelModel ?? item.model;
            const favoriteModelBrand = resolveModelBrand(favoriteModelId);
            const showFavoriteModelBrand = Boolean(
              favoriteModelBrand && favoriteModelBrand.asset !== agentBrand(item.runtime).asset,
            );

            return (
              <div
                key={item.key}
                className={[
                  'ump-model-row-shell',
                  isCurrentActive && 'is-active',
                  disabled && 'is-disabled',
                ].filter(Boolean).join(' ')}
              >
                <button
                  type="button"
                  role="option"
                  aria-selected={isCurrentActive}
                  aria-disabled={disabled || undefined}
                  aria-busy={Boolean(rowKey && pendingTargetKey === rowKey) || undefined}
                  data-ump-model-choice="true"
                  className={`ump-model-row${isCurrentActive ? ' is-active' : ''}`}
                  title={item.model ?? '默认模型'}
                  onClick={() => {
                    if (disabled) return;
                    if (targetInstance) {
                      if (isChannelItem && modelWriter(targetInstance.runtime)) {
                        onSelectChannelCombination(targetInstance, item);
                      } else {
                        onSelectModel(
                          targetInstance,
                          item.model,
                          itemEffort,
                          modelCombination(targetInstance, item.model, modelSource(targetInstance), itemEffort),
                        );
                      }
                    } else if (canQuickAdd && onQuickAddRuntime) {
                      onClose();
                      onQuickAddRuntime(item.runtime);
                    }
                  }}
                >
                  <AgentAvatar runtime={item.runtime} className="ump-model-avatar"/>
                  <span className="ump-model-copy">
                    <span className="ump-model-primary">
                      {showFavoriteModelBrand && (
                        <ModelBrandIcon model={favoriteModelId} size={14} fallback="none" className="ump-model-brand"/>
                      )}
                      <span className="ump-model-name">{displayLabel}</span>
                    </span>
                    <span className="ump-model-sub">{detailParts.join(' · ')}</span>
                  </span>
                  {rowKey && pendingTargetKey === rowKey ? (
                    <LoaderCircle size={14} className="spin ump-model-mark" aria-hidden="true"/>
                  ) : isCurrentActive ? (
                    <Check size={14} className="ump-model-mark" aria-hidden="true"/>
                  ) : isChannelItem ? (
                    <ChevronRight size={14} className="ump-model-mark is-muted" aria-hidden="true"/>
                  ) : null}
                </button>
                <span className="ump-model-trailing">
                  <button
                    type="button"
                    className="ump-star-btn is-favorited"
                    aria-label={`取消收藏 ${displayLabel}`}
                    aria-pressed={true}
                    title="取消收藏"
                    disabled={busy || locked}
                    onClick={event => {
                      event.stopPropagation();
                      preferences.toggle(item);
                    }}
                  >
                    <Star size={16} fill="currentColor" aria-hidden="true"/>
                  </button>
                </span>
              </div>
            );
          })}

          {!matchingFavorites.length && (
            <p className="ump-inline-note">
              {preferences.favorites.length
                ? '没有匹配的收藏模型。'
                : '还没有收藏的模型组合。'}
            </p>
          )}
        </div>
      </section>

      <TraitsColumn
        instance={currentInstance && !instanceBlocked(currentInstance) ? currentInstance : null}
        modelLabel={activeModelShort}
        modelTitle={currentModel ?? activeFallbackName}
        origin="native"
        effectiveEffort={effectiveEffort}
        effortState={effortState}
        effortChoices={effortChoices}
        effortRowDisabled={!currentInstance || busy || locked || !connected || commandConflict}
        catalogLoading={catalog.loading}
        connected={connected}
        busy={busy}
        locked={locked}
        commandConflict={commandConflict}
        targetControls={targetControls}
        traitsRef={traitsRef}
        onFocusModels={focusActiveOrFirstRow}
        onSelectEffort={value => {
          if (!currentInstance || !recordedSource) return;
          onSelectModel(
            currentInstance,
            currentModel,
            value,
            modelCombination(currentInstance, currentModel, recordedSource, value),
          );
        }}
        onRetryCatalog={catalog.reload}
        onChangeControls={patch => {
          if (currentInstance) onChangeControls(currentInstance, patch);
        }}
      />
    </>
  );
}

/**
 * T3 Code-inspired three-column picker:
 * Left (Agent search + ★ Favorites + Agents) | Center (Model underline search + flat Model rows) | Right (Thinking checklist + Speed/Fast Mode).
 * Supports 1-click zero-modal Agent, model, and effort switching with automatic profile enablement.
 */
export default function UnifiedModelPopover({
  api,
  configApi,
  project,
  instances,
  runtimeOptions,
  readyRuntimes,
  connected,
  anchor,
  initialFocus = 'model',
  source,
  executorCount,
  onClose,
  onCoordinatorSaved,
  onModelSaved,
  onControlsSaved,
  onQuickAddRuntime,
  onOpenInstallGuide,
  onCreateInstance,
  onConfigureInstance,
  onConfigureSource,
  onManageTeam,
  onRefresh,
  onFailure,
  trackSettingsCommit,
}: UnifiedModelPopoverProps) {
  const runTrackedCommit = <T,>(task: () => Promise<T>): Promise<T> =>
    trackSettingsCommit ? trackSettingsCommit(task) : task();
  const currentId = project.coordinator?.instance_id ?? '';
  const [reviewedInstances, setReviewedInstances] = useState<Record<string, AgentInstance>>({});
  const effectiveInstances = useMemo(
    () => instances.map(item => reviewedInstances[item.instance_id] ?? item),
    [instances, reviewedInstances],
  );
  const installedRuntimes = useMemo(
    () => new Set([
      ...(readyRuntimes ?? []).filter(item => item.installed).map(item => item.runtime),
      ...(runtimeOptions ?? []).filter(item => item.detection.status === 'found').map(item => item.runtime),
    ]),
    [readyRuntimes, runtimeOptions],
  );
  const instanceBlocked = useCallback(
    (instance: AgentInstance) => unavailableInstance(instance) && !installedRuntimes.has(instance.runtime),
    [installedRuntimes],
  );
  const eligible = useMemo(() => {
    return effectiveInstances
      .filter(item => item.roles.includes('coordinator'))
      .sort((a, b) => {
        if (a.instance_id === currentId) return -1;
        if (b.instance_id === currentId) return 1;
        const available = Number(b.availability === 'available') - Number(a.availability === 'available');
        if (available) return available;
        const rankA = POPULAR_RUNTIME_ORDER.indexOf(a.runtime);
        const rankB = POPULAR_RUNTIME_ORDER.indexOf(b.runtime);
        return (rankA >= 0 ? rankA : 100) - (rankB >= 0 ? rankB : 100);
      });
  }, [effectiveInstances, currentId]);

  const currentInstance = eligible.find(item => item.instance_id === currentId);
  const [browseTarget, setBrowseTarget] = useState<string>(
    () => currentId || eligible.find(item => !instanceBlocked(item))?.instance_id || eligible[0]?.instance_id || FAVORITES_TARGET,
  );
  const [agentQuery, setAgentQuery] = useState('');
  const [modelQuery, setModelQuery] = useState('');
  const [showMoreUninstalled, setShowMoreUninstalled] = useState(false);
  const [switchingId, setSwitchingId] = useState<string | null>(null);
  const [savingPostSwitch, setSavingPostSwitch] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [refreshNonce, setRefreshNonce] = useState(0);
  const [pendingTargetKey, setPendingTargetKey] = useState<string | null>(null);
  const [combinationTarget, setCombinationTarget] = useState<{ instance: AgentInstance; combination: ModelCombination } | null>(null);
  const [partialCombination, setPartialCombination] = useState<{ instanceId: string; selection: ModelCombination; progress: ModelCombinationProgress } | null>(null);

  const agentComposing = useRef(false);
  const mountedRef = useRef(true);
  const agentSearchRef = useRef<HTMLInputElement>(null);
  const modelSearchRef = useRef<HTMLInputElement>(null);
  const railRef = useRef<HTMLElement>(null);
  const modelsRef = useRef<HTMLDivElement>(null);
  const traitsRef = useRef<HTMLDivElement>(null);
  const postSwitchProjectRef = useRef<ProjectSnapshot | null>(null);
  const listId = useId();

  const apiRef = useLatest(api);
  const onFailureRef = useLatest(onFailure);
  const onModelSavedRef = useLatest(onModelSaved);
  const onCoordinatorSavedRef = useLatest(onCoordinatorSaved);
  const preferences = useModelPreferences();
  const command = useCommand(onFailure);
  const channels = useModelChannels(configApi, connected);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const locked = command.locked || savingPostSwitch;

  useEffect(() => {
    if (!command.busy && !savingPostSwitch) {
      setPendingTargetKey(null);
      setSwitchingId(null);
    }
  }, [command.busy, savingPostSwitch]);

  const review = useCallback(async () => {
    const directory = await apiRef.current.instances(project.project_id);
    const updated: Record<string, AgentInstance> = {};
    for (const item of directory.items) updated[item.instance_id] = item;
    if (mountedRef.current) setReviewedInstances(updated);
    await onRefresh();
  }, [apiRef, onRefresh, project.project_id]);

  async function refreshDetection() {
    if (refreshing) return;
    setRefreshing(true);
    try {
      await review();
      channels.reload();
      setRefreshNonce(value => value + 1);
    } catch (error) {
      onFailure(asApiError(error));
    } finally {
      if (mountedRef.current) setRefreshing(false);
    }
  }

  /** Always save against the freshest known copy of the instance so CAS never uses a stale version. */
  function freshest(target: AgentInstance) {
    return effectiveInstances.find(item => item.instance_id === target.instance_id) ?? target;
  }

  function commitCurrentModel(rawTarget: AgentInstance, model: string | null, effort: string | null, combo: ModelCombination, appliedCombination = false) {
    if (locked) return;
    const target = freshest(rawTarget);
    const currentModel = target.model ?? null;
    const currentEffort = target.reasoning_effort ?? null;
    if (model === currentModel && effort === currentEffort) {
      preferences.remember(combo);
      if (appliedCombination) {
        void onRefresh();
        onModelSaved(target);
      }
      if (postSwitchProjectRef.current) {
        const nextProject = postSwitchProjectRef.current;
        postSwitchProjectRef.current = null;
        onCoordinatorSaved(nextProject);
      } else {
        onClose();
      }
      return;
    }
    if (!connected || command.conflict) return;
    const rowKey = `${target.instance_id}:native:${model ?? '__default__'}`;
    setPendingTargetKey(rowKey);
    const body = {
      command_id: newId('command'),
      expected_version: target.version,
      label: target.label,
      runtime: target.runtime,
      model,
      ...(effort !== currentEffort ? { reasoning_effort: effort } : {}),
    };
    const effortChanged = effort !== currentEffort;
    command.execute(
      () => runTrackedCommit(() => retryOnceOnInstanceConflict(
        apiRef.current,
        project.project_id,
        target.instance_id,
        () => apiRef.current.saveInstance(project.project_id, target.instance_id, body),
        fresh => {
          if (fresh.runtime !== target.runtime) return null;
          return () => apiRef.current.saveInstance(project.project_id, fresh.instance_id, {
            command_id: newId('command'),
            expected_version: fresh.version,
            label: fresh.label,
            runtime: fresh.runtime,
            model,
            ...(effortChanged ? { reasoning_effort: effort } : {}),
          });
        },
      )),
      saved => {
        setPendingTargetKey(null);
        preferences.remember(combo);
        onModelSaved(saved);
        if (postSwitchProjectRef.current) {
          const nextProject = postSwitchProjectRef.current;
          postSwitchProjectRef.current = null;
          onCoordinatorSaved(nextProject);
        } else {
          onClose();
        }
      },
    );
  }

  function handleCloneModel(
    rawTarget: AgentInstance,
    model: string,
    effort: string | null,
    combo: ModelCombination,
  ) {
    if (locked || !connected || command.conflict) return;
    const target = freshest(rawTarget);
    const baseLabel = `${instanceRuntimeLabel(target)} · ${shortModelName(model)}`;
    const existing = new Set(effectiveInstances.map(item => item.label));
    let label = baseLabel;
    if (existing.has(label)) {
      let index = 2;
      while (existing.has(`${baseLabel} (${index})`)) index += 1;
      label = `${baseLabel} (${index})`;
    }
    const id = newId('instance');
    const rowKey = `clone:${target.instance_id}:${model}`;
    setPendingTargetKey(rowKey);
    command.execute(
      async () => {
        const created = await apiRef.current.saveInstance(project.project_id, id, {
          command_id: newId('command'),
          expected_version: '0',
          label,
          runtime: target.runtime,
          model,
          ...(effort !== null ? { reasoning_effort: effort } : {}),
        });
        try {
          return await useDefaultSource(apiRef.current, project.project_id, created, newId('command'));
        } catch {
          return created;
        }
      },
      created => {
        setPendingTargetKey(null);
        preferences.remember(combo);
        void onRefresh();
        publishToast({
          id: `clone-instance-${created.instance_id}`,
          message: `已另建助手「${created.label}」，可在团队与派工中与原助手同时使用。`,
          tone: 'success',
          durationMs: 4500,
        });
      },
    );
  }

  function switchCoordinatorAndApply(
    rawTarget: AgentInstance,
    override: PendingOverride | null,
    channelOverride: PendingChannelOverride | null,
    rowKey?: string,
    rememberedCombo?: ModelCombination,
  ) {
    if (locked || !connected || command.conflict) return;
    const target = freshest(rawTarget);
    if (instanceBlocked(target)) {
      onConfigureInstance(target.instance_id);
      return;
    }
    const ids = { enable: newId('command'), select: newId('command'), saveModel: newId('command') };
    const runtimeOption = runtimeOptions?.find(item => item.runtime === target.runtime);
    let enabledInstance: AgentInstance | null = null;
    let resolvedMode: 'automatic' | 'fine' | null = null;
    let switchedProject: ProjectSnapshot | null = null;
    let savedModelInstance: AgentInstance | null = null;
    let channelLatestInstance: AgentInstance | null = null;

    setSwitchingId(target.instance_id);
    setPendingTargetKey(rowKey ?? null);
    setSavingPostSwitch(true);

    command.execute(
      () => runTrackedCommit(async () => {
        try {
          if (!enabledInstance) {
            if (target.availability !== 'available') {
              const enabled = await apiRef.current.enableTeamRuntime(project.project_id, {
                command_id: ids.enable,
                runtime: target.runtime,
              });
              enabledInstance = enabled.instance;
            } else {
              enabledInstance = target;
            }
          }
          if (!resolvedMode) {
            let targetMode: 'automatic' | 'fine' = project.mode;
            if (targetMode === 'fine') {
              if (runtimeOption && !runtimeOption.modes.fine) {
                targetMode = 'automatic';
              } else {
                const prof = await apiRef.current.nativeProfile(project.project_id, enabledInstance.instance_id).catch(() => null);
                if (prof && !prof.configured) {
                  const enabled = await apiRef.current.enableTeamRuntime(project.project_id, {
                    command_id: ids.enable,
                    runtime: enabledInstance.runtime,
                  });
                  enabledInstance = enabled.instance;
                  const rechecked = await apiRef.current.nativeProfile(project.project_id, enabledInstance.instance_id).catch(() => null);
                  if (rechecked && !rechecked.capabilities.fine) targetMode = 'automatic';
                } else if (prof && !prof.capabilities.fine) {
                  targetMode = 'automatic';
                }
              }
            }
            resolvedMode = targetMode;
          }
          // Save the requested model/effort BEFORE activating this instance as
          // coordinator so backend coordinator warmup immediately launches with
          // the chosen model instead of starting a stale-model process first.
          if (override && !savedModelInstance) {
            const directory = await apiRef.current.instances(project.project_id);
            const latest = directory.items.find(item => item.instance_id === enabledInstance!.instance_id);
            if (!latest) {
              throw new ApiError('instance_missing', '找不到所选实例，模型没有保存，请刷新后重试。');
            }
            const latestModel = latest.model ?? null;
            const latestEffort = latest.reasoning_effort ?? null;
            if (override.model !== latestModel || override.effort !== latestEffort) {
              savedModelInstance = await retryOnceOnInstanceConflict(
                apiRef.current,
                project.project_id,
                latest.instance_id,
                () => apiRef.current.saveInstance(project.project_id, latest.instance_id, {
                  command_id: ids.saveModel,
                  expected_version: latest.version,
                  label: latest.label,
                  runtime: latest.runtime,
                  model: override.model,
                  ...(override.effort !== latestEffort ? { reasoning_effort: override.effort } : {}),
                }),
                newer => {
                  if (newer.runtime !== latest.runtime) return null;
                  return () => apiRef.current.saveInstance(project.project_id, newer.instance_id, {
                    command_id: newId('command'),
                    expected_version: newer.version,
                    label: newer.label,
                    runtime: newer.runtime,
                    model: override.model,
                    ...(override.effort !== (newer.reasoning_effort ?? null) ? { reasoning_effort: override.effort } : {}),
                  });
                },
              );
            } else {
              savedModelInstance = latest;
            }
          }
          if (!switchedProject) {
            const fresh = await apiRef.current.project(project.project_id);
            switchedProject = await retryOnceOnProjectConflict(
              apiRef.current,
              project.project_id,
              () => apiRef.current.selectCoordinator(project.project_id, {
                command_id: ids.select,
                expected_version: fresh.version,
                instance_id: enabledInstance!.instance_id,
                executor_ids: fresh.executor_ids,
                mode: resolvedMode!,
              }),
              latest => {
                if (!latest.available_actions.includes('select_coordinator')) return null;
                return () => apiRef.current.selectCoordinator(project.project_id, {
                  command_id: newId('command'),
                  expected_version: latest.version,
                  instance_id: enabledInstance!.instance_id,
                  executor_ids: latest.executor_ids,
                  mode: resolvedMode!,
                });
              },
            );
          }
          if (channelOverride && !channelLatestInstance) {
            const directory = await apiRef.current.instances(project.project_id);
            const latest = directory.items.find(item => item.instance_id === enabledInstance!.instance_id);
            if (!latest) {
              throw new ApiError('instance_missing', '切换后找不到所选实例，渠道组合没有写入，请刷新后重试。');
            }
            channelLatestInstance = latest;
          }
          return {
            nextProject: switchedProject,
            instance: savedModelInstance ?? enabledInstance,
            savedModel: savedModelInstance,
            channelInstance: channelLatestInstance,
            modeFallback: project.mode === 'fine' && resolvedMode === 'automatic',
          };
        } finally {
          if (mountedRef.current) setSavingPostSwitch(false);
        }
      }),
      result => {
        if (mountedRef.current) {
          setSavingPostSwitch(false);
          setSwitchingId(null);
          setPendingTargetKey(null);
        }
        if (channelOverride && result.channelInstance && configApi && modelWriter(result.channelInstance.runtime)) {
          postSwitchProjectRef.current = result.nextProject;
          if (mountedRef.current) {
            setCombinationTarget({ instance: result.channelInstance, combination: channelOverride.combination });
          }
          return;
        }
        if (override) {
          preferences.remember(override.combination);
        } else if (rememberedCombo) {
          preferences.remember(rememberedCombo);
        }
        if (result.savedModel) {
          onModelSavedRef.current(result.savedModel);
        }
        onCoordinatorSavedRef.current(result.nextProject);
        const appliedModel = override ? override.model : rememberedCombo?.model;
        const resolvedAppliedModel = appliedModel?.trim() || result.instance.configured_model?.trim() || null;
        const modelLabelPart = override || rememberedCombo
          ? ` · ${resolvedAppliedModel ? shortModelName(resolvedAppliedModel) : modelDefault(result.instance.runtime)}`
          : '';
        publishToast({
          id: 'chat-configuration-saved',
          message: `已切换为 ${result.instance.label}${modelLabelPart}${result.modeFallback ? '（自动模式）' : ''}`,
          tone: 'success',
        });
      },
    );
  }

  function handleSelectModel(rawTarget: AgentInstance, model: string | null, effort: string | null, combo: ModelCombination) {
    const target = freshest(rawTarget);
    if (target.instance_id === currentId) {
      commitCurrentModel(target, model, effort, combo);
      return;
    }
    const targetModel = target.model ?? null;
    const targetEffort = target.reasoning_effort ?? null;
    const needsOverride = model !== targetModel || effort !== targetEffort;
    const rowKey = `${target.instance_id}:native:${model ?? '__default__'}`;
    switchCoordinatorAndApply(
      target,
      needsOverride ? { instanceId: target.instance_id, model, effort, combination: combo } : null,
      null,
      rowKey,
      combo,
    );
  }

  function handleSelectChannelCombination(rawTarget: AgentInstance, combo: ModelCombination) {
    if (locked || !connected || command.conflict) return;
    const target = freshest(rawTarget);
    const writer = modelWriter(target.runtime);
    if (!configApi || !writer) {
      handleSelectModel(target, combo.model, modelCombinationEffort(combo), combo);
      return;
    }
    if (target.instance_id === currentId) {
      command.clear();
      setCombinationTarget({ instance: target, combination: combo });
      return;
    }
    switchCoordinatorAndApply(target, null, { instanceId: target.instance_id, combination: combo });
  }

  function commitInstanceControls(rawTarget: AgentInstance, patch: RuntimeControlPatch) {
    if (locked || !connected || command.conflict) return;
    const target = freshest(rawTarget);
    const body: InstanceWrite = {
      command_id: newId('command'),
      expected_version: target.version,
      label: target.label,
      runtime: target.runtime,
      model: target.model ?? null,
      ...(patch.service_tier !== undefined ? { service_tier: patch.service_tier } : {}),
      ...(patch.fast_mode !== undefined ? { fast_mode: patch.fast_mode } : {}),
      ...(patch.ultracode !== undefined ? { ultracode: patch.ultracode } : {}),
    };
    command.execute(
      () => runTrackedCommit(() => retryOnceOnInstanceConflict(
        apiRef.current,
        project.project_id,
        target.instance_id,
        () => apiRef.current.saveInstance(project.project_id, target.instance_id, body),
        fresh => {
          if (fresh.runtime !== target.runtime) return null;
          return () => apiRef.current.saveInstance(project.project_id, fresh.instance_id, {
            command_id: newId('command'),
            expected_version: fresh.version,
            label: fresh.label,
            runtime: fresh.runtime,
            model: fresh.model ?? null,
            ...(patch.service_tier !== undefined ? { service_tier: patch.service_tier } : {}),
            ...(patch.fast_mode !== undefined ? { fast_mode: patch.fast_mode } : {}),
            ...(patch.ultracode !== undefined ? { ultracode: patch.ultracode } : {}),
          });
        },
      )),
      saved => {
        if (mountedRef.current) {
          setReviewedInstances(current => ({ ...current, [saved.instance_id]: saved }));
        }
        (onControlsSaved ?? onModelSaved)(saved);
      },
    );
  }

  // Strictly scope Left-column filtering to `agentQuery` (never coupled with `modelQuery`).
  const agentNeedle = agentQuery.trim().toLocaleLowerCase();
  const showFavoritesEntry = !agentNeedle || '收藏 favorites starred ★'.includes(agentNeedle);

  const instanceMatchesAgentQuery = useCallback((instance: AgentInstance) => {
    if (!agentNeedle) return true;
    return [instance.label, instanceRuntimeLabel(instance), instance.runtime]
      .some(value => value.toLocaleLowerCase().includes(agentNeedle));
  }, [agentNeedle]);

  const railInstances = useMemo(() => eligible.filter(instanceMatchesAgentQuery), [eligible, instanceMatchesAgentQuery]);

  // Searching Agents jumps the browsed target to the first matched Agent unless user is on ★ Favorites.
  useEffect(() => {
    if (!agentNeedle || browseTarget === FAVORITES_TARGET) return;
    if (!railInstances.length || railInstances.some(item => item.instance_id === browseTarget)) return;
    setBrowseTarget(railInstances[0].instance_id);
  }, [agentNeedle, railInstances, browseTarget]);

  const existingRuntimes = useMemo(() => new Set(effectiveInstances.map(item => item.runtime)), [effectiveInstances]);

  const installedUnconfigured = useMemo(() => {
    const sourceList: ReadyRuntimeOption[] = readyRuntimes
      ? [...readyRuntimes]
      : (runtimeOptions ?? [])
        .filter(item => item.roles.includes('coordinator') && item.detection.status === 'found')
        .map(item => ({
          runtime: item.runtime,
          label: item.display_name,
          installed: true,
          experimental: !item.launch.verified,
        }));
    return sourceList
      .filter(
        item =>
          item.installed
          && !existingRuntimes.has(item.runtime)
          && (!agentNeedle || item.label.toLocaleLowerCase().includes(agentNeedle) || item.runtime.toLocaleLowerCase().includes(agentNeedle)),
      )
      .sort((a, b) => Number(Boolean(a.experimental)) - Number(Boolean(b.experimental)));
  }, [readyRuntimes, runtimeOptions, existingRuntimes, agentNeedle]);

  const uninstalledRuntimes = useMemo(() => {
    const list = (runtimeOptions ?? [])
      .filter(
        item =>
          item.roles.includes('coordinator')
          && item.detection.status !== 'found'
          && !existingRuntimes.has(item.runtime)
          && (!agentNeedle || item.display_name.toLocaleLowerCase().includes(agentNeedle) || item.runtime.toLocaleLowerCase().includes(agentNeedle)),
      );
    return [...list].sort((a, b) => {
      const rankA = POPULAR_RUNTIME_ORDER.indexOf(a.runtime);
      const rankB = POPULAR_RUNTIME_ORDER.indexOf(b.runtime);
      const scoreA = rankA >= 0 ? rankA : 100 + Number(a.launch.state === 'blocked') * 50;
      const scoreB = rankB >= 0 ? rankB : 100 + Number(b.launch.state === 'blocked') * 50;
      return scoreA - scoreB || a.display_name.localeCompare(b.display_name);
    });
  }, [runtimeOptions, existingRuntimes, agentNeedle]);

  const uninstalledOpen = Boolean(agentNeedle) || showMoreUninstalled;
  const resolvedExecutorCount = executorCount ?? project.executor_ids.length;
  const lockReason = project.coordinator_lock_reason?.replace(/[。；;.\s]+$/u, '');
  const isFavoritesTarget = browseTarget === FAVORITES_TARGET;
  const browsed = isFavoritesTarget ? undefined : eligible.find(item => item.instance_id === browseTarget);

  function focusRail() {
    const items = Array.from(railRef.current?.querySelectorAll<HTMLElement>('[data-ump-rail-item]:not(:disabled)') ?? []);
    (items.find(item => item.getAttribute('aria-current') === 'true') ?? items[0])?.focus();
  }

  function handleAgentSearchKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (composingKey(event, agentComposing.current)) return;
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      const first = railRef.current?.querySelector<HTMLElement>('[data-ump-rail-item]:not(:disabled), .ump-rail-runtime:not(:disabled)');
      first?.focus();
      return;
    }
    if (event.key === 'ArrowRight' && event.currentTarget.selectionStart === event.currentTarget.value.length) {
      event.preventDefault();
      modelSearchRef.current?.focus();
      return;
    }
    if (event.key === 'Enter' && agentNeedle) {
      event.preventDefault();
      const first = railRef.current?.querySelector<HTMLElement>('[data-ump-rail-item]:not(:disabled), .ump-rail-runtime:not(:disabled)');
      first?.click();
    }
  }

  function handleRailKeyDown(event: KeyboardEvent<HTMLElement>) {
    const target = event.target as HTMLElement | null;
    if (target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA')) return;
    if (event.key === 'ArrowRight' && target?.hasAttribute('data-ump-rail-item')) {
      const first = modelsRef.current?.querySelector<HTMLElement>('[data-ump-model-choice="true"][aria-selected="true"]')
        ?? modelsRef.current?.querySelector<HTMLElement>('[data-ump-model-choice="true"]');
      if (first) {
        event.preventDefault();
        first.focus();
      } else if (modelSearchRef.current) {
        event.preventDefault();
        modelSearchRef.current.focus();
      }
      return;
    }
    moveFocus(
      event,
      railRef.current,
      '[data-ump-rail-item]:not(:disabled), .ump-rail-runtime:not(:disabled), .ump-rail-more-toggle:not(:disabled)',
      () => agentSearchRef.current?.focus(),
    );
  }

  function wrapPortal(node: ReactNode) {
    return typeof document !== 'undefined' ? createPortal(node, document.body) : node;
  }

  if (combinationTarget && configApi) {
    const writer = modelWriter(combinationTarget.instance.runtime);
    if (writer) {
      return wrapPortal(
        <ModelCombinationDialog
          api={api}
          configApi={configApi}
          projectId={project.project_id}
          instance={combinationTarget.instance}
          runtime={writer}
          selection={combinationTarget.combination}
          progress={
            partialCombination?.instanceId === combinationTarget.instance.instance_id
              && partialCombination.selection.key === combinationTarget.combination.key
              ? partialCombination.progress
              : undefined
          }
          connected={connected}
          command={command}
          onClose={progress => {
            if (command.locked) return;
            if (progress) {
              setPartialCombination({
                instanceId: combinationTarget.instance.instance_id,
                selection: combinationTarget.combination,
                progress,
              });
            }
            setCombinationTarget(null);
            channels.reload();
            command.clear();
            if (postSwitchProjectRef.current) {
              const nextProject = postSwitchProjectRef.current;
              postSwitchProjectRef.current = null;
              onCoordinatorSaved(nextProject);
            }
          }}
          onApply={item => commitCurrentModel(combinationTarget.instance, item.model, modelCombinationEffort(item), item, true)}
          onModelOnly={() =>
            commitCurrentModel(
              combinationTarget.instance,
              combinationTarget.combination.model,
              combinationTarget.instance.reasoning_effort ?? null,
              modelCombination(
                combinationTarget.instance,
                combinationTarget.combination.model,
                modelSource(combinationTarget.instance),
                combinationTarget.instance.reasoning_effort ?? null,
              ),
            )
          }
          onReview={review}
          onFailure={onFailure}
        />,
      );
    }
  }

  function renderRailItem(instance: AgentInstance) {
    const isCurrent = instance.instance_id === currentId;
    const isBrowsed = !isFavoritesTarget && instance.instance_id === browseTarget;
    const isUnavailable = instanceBlocked(instance);
    const statusText = instance.availability !== 'available' ? AVAILABILITY[instance.availability] : null;
    const isSwitchingThis = switchingId === instance.instance_id && !isCurrent && (command.busy || savingPostSwitch);
    const button = (
      <button
        type="button"
        data-ump-rail-item="true"
        className={[
          'ump-rail-item',
          isBrowsed && 'is-browsed',
          isCurrent && 'is-current',
          isUnavailable && 'is-unavailable',
        ].filter(Boolean).join(' ')}
        aria-current={isBrowsed ? 'true' : undefined}
        title={`${instance.label} · ${instanceRuntimeLabel(instance)}`}
        onFocus={() => setBrowseTarget(instance.instance_id)}
        onClick={() => setBrowseTarget(instance.instance_id)}
      >
        <AgentAvatar runtime={instance.runtime}/>
        <span className="ump-rail-name">{instance.label}</span>
        {isSwitchingThis ? (
          <LoaderCircle size={12} className="spin ump-rail-mark" aria-hidden="true"/>
        ) : isCurrent ? (
          <span className="ump-rail-active-dot" aria-label="当前"/>
        ) : statusText ? (
          <span className={`ump-rail-badge${isUnavailable ? ' is-warn' : ''}`}>{statusText}</span>
        ) : null}
      </button>
    );
    return (
      <div key={instance.instance_id} className="ump-rail-row">
        {button}
      </div>
    );
  }

  const agentSearchId = `${listId}-agent-search`;

  return wrapPortal(
    <Modal
      title="选择主控与模型"
      onClose={onClose}
      closeDisabled={locked}
      className="choice-popover unified-model-popover"
      anchor={anchor}
      anchorMinHeight={400}
      anchorAlign="end"
    >
      <div className="ump-shell">
        <div className="ump-body">
          <nav ref={railRef} className="ump-col ump-rail" aria-label="Agent 列表" onKeyDown={handleRailKeyDown}>
            <div
              className="ump-col-search ump-agent-search"
              onCompositionStart={() => { agentComposing.current = true; }}
              onCompositionEnd={() => { agentComposing.current = false; }}
            >
              <Search size={14} aria-hidden="true"/>
              <label htmlFor={agentSearchId} className="sr-only">搜索 Agent</label>
              <input
                ref={agentSearchRef}
                id={agentSearchId}
                data-autofocus={initialFocus === 'agent' ? true : undefined}
                type="search"
                value={agentQuery}
                placeholder="搜索 Agent…"
                autoComplete="off"
                spellCheck={false}
                disabled={locked}
                onChange={event => setAgentQuery(event.target.value)}
                onKeyDown={handleAgentSearchKeyDown}
              />
              {agentQuery && (
                <button
                  type="button"
                  className="ump-search-clear"
                  aria-label="清除 Agent 搜索"
                  disabled={locked}
                  onClick={() => {
                    setAgentQuery('');
                    agentSearchRef.current?.focus();
                  }}
                >
                  <X size={16} aria-hidden="true"/>
                </button>
              )}
            </div>

            <div className="ump-rail-scroll">
              {showFavoritesEntry && (
                <>
                  <div className="ump-rail-row">
                    <button
                      type="button"
                      data-ump-rail-item="favorites"
                      className={[
                        'ump-rail-item',
                        'ump-rail-favorites',
                        isFavoritesTarget && 'is-browsed',
                      ].filter(Boolean).join(' ')}
                      aria-current={isFavoritesTarget ? 'true' : undefined}
                      onFocus={() => setBrowseTarget(FAVORITES_TARGET)}
                      onClick={() => setBrowseTarget(FAVORITES_TARGET)}
                    >
                      <Star
                        size={14}
                        fill={isFavoritesTarget || preferences.favorites.length > 0 ? 'currentColor' : 'none'}
                        className="ump-rail-star-icon"
                        aria-hidden="true"
                      />
                      <span className="ump-rail-name">收藏</span>
                      {preferences.favorites.length > 0 && (
                        <small className="ump-rail-count">{preferences.favorites.length}</small>
                      )}
                    </button>
                  </div>
                  {(railInstances.length > 0 || installedUnconfigured.length > 0 || uninstalledRuntimes.length > 0) && (
                    <div className="ump-rail-divider" aria-hidden="true"/>
                  )}
                </>
              )}

              {railInstances.map(renderRailItem)}

              {!railInstances.length && !installedUnconfigured.length && !showFavoritesEntry && (
                <p className="ump-rail-empty">
                  {eligible.length ? '没有匹配的 Agent。' : '还没有可担任主控的实例。'}
                </p>
              )}
              {!railInstances.length && !installedUnconfigured.length && showFavoritesEntry && eligible.length > 0 && agentNeedle && (
                <p className="ump-rail-empty">没有匹配的 Agent。</p>
              )}

              {installedUnconfigured.length > 0 && onQuickAddRuntime && (
                <div className="ump-rail-section">
                  {installedUnconfigured.map(item => (
                    <button
                      key={item.runtime}
                      type="button"
                      className="ump-rail-runtime"
                      disabled={!connected || locked}
                      title={`启用 ${item.label}`}
                      onClick={() => {
                        onClose();
                        onQuickAddRuntime(item.runtime);
                      }}
                    >
                      <AgentAvatar runtime={item.runtime}/>
                      <span className="ump-rail-runtime-label">{item.label}</span>
                      <span className="ump-rail-runtime-action">
                        <Plus size={11} aria-hidden="true"/>
                        <span>启用</span>
                      </span>
                    </button>
                  ))}
                </div>
              )}

              {uninstalledRuntimes.length > 0 && (
                <div className="ump-rail-section ump-rail-more">
                  <button
                    type="button"
                    className="ump-rail-more-toggle"
                    aria-expanded={uninstalledOpen}
                    disabled={locked || Boolean(agentNeedle)}
                    onClick={() => setShowMoreUninstalled(value => !value)}
                  >
                    {uninstalledOpen ? <ChevronDown size={12} aria-hidden="true"/> : <ChevronRight size={12} aria-hidden="true"/>}
                    <span>更多 Agent</span>
                    <small>{uninstalledRuntimes.length}</small>
                  </button>
                  {uninstalledOpen && uninstalledRuntimes.map(item => (
                    <button
                      key={item.runtime}
                      type="button"
                      className="ump-rail-runtime is-uninstalled"
                      disabled={locked || !onOpenInstallGuide}
                      title={`${item.display_name} 安装指引`}
                      onClick={() => {
                        if (!onOpenInstallGuide) return;
                        onClose();
                        onOpenInstallGuide(item.runtime);
                      }}
                    >
                      <AgentAvatar runtime={item.runtime}/>
                      <span className="ump-rail-runtime-label">{item.display_name}</span>
                      <span className="ump-rail-runtime-action">
                        <Download size={11} aria-hidden="true"/>
                        <span>安装</span>
                      </span>
                    </button>
                  ))}
                </div>
              )}
            </div>
          </nav>

          {isFavoritesTarget ? (
            <FavoritesPanes
              api={api}
              projectId={project.project_id}
              currentInstance={currentInstance}
              eligibleInstances={eligible}
              installedUnconfigured={installedUnconfigured}
              instanceBlocked={instanceBlocked}
              connected={connected}
              modelQuery={modelQuery}
              onModelQueryChange={setModelQuery}
              autofocusSearch={initialFocus === 'model'}
              source={source}
              busy={command.busy}
              locked={locked}
              commandConflict={command.conflict}
              pendingTargetKey={pendingTargetKey}
              refreshNonce={refreshNonce}
              listId={listId}
              listRef={modelsRef}
              modelSearchRef={modelSearchRef}
              traitsRef={traitsRef}
              onFocusRail={focusRail}
              onSelectModel={handleSelectModel}
              onSelectChannelCombination={handleSelectChannelCombination}
              onChangeControls={commitInstanceControls}
              onQuickAddRuntime={onQuickAddRuntime}
              onClose={onClose}
              onFailure={onFailure}
            />
          ) : browsed && !instanceBlocked(browsed) ? (
            <RuntimePanes
              key={browsed.instance_id}
              api={api}
              projectId={project.project_id}
              instance={browsed}
              allInstances={effectiveInstances}
              isCurrent={browsed.instance_id === currentId}
              connected={connected}
              modelQuery={modelQuery}
              onModelQueryChange={setModelQuery}
              autofocusSearch={initialFocus === 'model'}
              channels={channels.channels}
              channelsLoading={channels.loading}
              channelsError={channels.error}
              onReloadChannels={channels.reload}
              source={browsed.instance_id === currentId ? source : undefined}
              busy={command.busy}
              locked={locked}
              commandConflict={command.conflict}
              pendingTargetKey={pendingTargetKey}
              refreshNonce={refreshNonce}
              listId={listId}
              listRef={modelsRef}
              modelSearchRef={modelSearchRef}
              traitsRef={traitsRef}
              onFocusRail={focusRail}
              onSelectModel={handleSelectModel}
              onCloneModel={handleCloneModel}
              onSelectChannelCombination={handleSelectChannelCombination}
              onChangeControls={commitInstanceControls}
              onFailure={onFailure}
            />
          ) : (
            <>
              <div className="ump-col ump-models-col ump-placeholder-col">
                {browsed ? (
                  <div className="ump-placeholder">
                    <AgentAvatar runtime={browsed.runtime}/>
                    <strong>{browsed.label} 当前不可用</strong>
                    <p>{AVAILABILITY[browsed.availability]}{browsed.detail ? `：${browsed.detail}` : ''}</p>
                    <Button
                      size="sm"
                      variant="quiet"
                      icon={<Settings2 size={13} strokeWidth={1.75} aria-hidden="true"/>}
                      disabled={locked}
                      onClick={() => onConfigureInstance(browsed.instance_id)}
                    >
                      核对配置
                    </Button>
                  </div>
                ) : (
                  <div className="ump-placeholder">
                    <p>{eligible.length ? '从左侧选择 Agent 查看模型。' : '还没有可担任主控的实例。'}</p>
                  </div>
                )}
              </div>
              <TraitsColumn
                instance={null}
                modelLabel=""
                modelTitle=""
                origin="native"
                effectiveEffort={null}
                effortState={{ kind: 'pending', text: '选择可用的 Agent 后可调整思考深度' }}
                effortChoices={[]}
                effortRowDisabled={true}
                catalogLoading={false}
                connected={connected}
                busy={command.busy}
                locked={locked}
                commandConflict={command.conflict}
                targetControls={undefined}
                traitsRef={traitsRef}
                onFocusModels={focusRail}
                onSelectEffort={() => undefined}
                onRetryCatalog={() => undefined}
                onChangeControls={() => undefined}
              />
            </>
          )}
        </div>

        <div className="ump-status" aria-live="polite">
          {savingPostSwitch && (
            <p className="ump-status-line" role="status">
              <LoaderCircle size={12} className="spin" aria-hidden="true"/>
              <span>正在切换并应用配置…</span>
            </p>
          )}
          {partialCombination && (
            <p className="ump-status-line is-warn">
              <span>
                渠道“{partialCombination.progress.prepared.channel.name}”已写入，模型 {partialCombination.selection.model ?? '默认模型'} 尚未保存。
              </span>
              <Button
                size="sm"
                variant="quiet"
                disabled={!connected || locked}
                onClick={() => {
                  const target = effectiveInstances.find(item => item.instance_id === partialCombination.instanceId);
                  if (target) setCombinationTarget({ instance: target, combination: partialCombination.selection });
                }}
              >
                继续完成组合
              </Button>
            </p>
          )}
          {lockReason && (
            <p className="ump-status-line is-warn">
              <Lock size={12} aria-hidden="true"/>
              <span>{lockReason}</span>
            </p>
          )}
          <CommandNotice command={command} connected={connected} onReview={review}/>
        </div>

        <footer className="ump-footer">
          <button
            type="button"
            className="ump-footer-btn is-icon-only"
            aria-label="刷新目录"
            disabled={!connected || locked || refreshing}
            title="刷新目录"
            onClick={() => { void refreshDetection(); }}
          >
            <RefreshCw size={16} className={refreshing ? 'spin' : undefined} aria-hidden="true"/>
          </button>
          <span className="ump-footer-spacer"/>
          <div className="ump-footer-actions">
            {currentInstance && onConfigureSource && (
              <button
                type="button"
                className="ump-footer-btn"
                aria-label="配置来源"
                title="配置来源"
                disabled={!connected || locked}
                onClick={() => {
                  onClose();
                  onConfigureSource(currentInstance.instance_id);
                }}
              >
                <Settings2 size={12} aria-hidden="true"/>
                <span>配置</span>
              </button>
            )}
            <button
              type="button"
              className="ump-footer-btn"
              aria-label="管理团队"
              title="管理团队"
              disabled={!connected || locked}
              onClick={() => {
                onClose();
                onManageTeam();
              }}
            >
              <Users size={12} aria-hidden="true"/>
              <span>团队</span>
              {resolvedExecutorCount > 0 && <small className="ump-footer-count">{resolvedExecutorCount}</small>}
            </button>
            <button
              type="button"
              className="ump-footer-btn"
              aria-label="新建实例"
              title="新建实例"
              disabled={!connected || locked}
              onClick={() => {
                onClose();
                onCreateInstance();
              }}
            >
              <Plus size={12} aria-hidden="true"/>
              <span>新建</span>
            </button>
          </div>
        </footer>
      </div>
    </Modal>,
  );
}

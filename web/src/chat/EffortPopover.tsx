import { useEffect, useState } from 'react';
import { ChevronRight, Info, LoaderCircle } from 'lucide-react';
import { ApiClient, ApiError, newId } from '../api';
import { ErrorDetail, Modal, TextButton, errorDetail } from '../ui';
import EffortSteppedSlider, { type EffortSteppedSliderStep } from './EffortSteppedSlider';
import RuntimeControlsTray from './RuntimeControlsTray';
import {
  buildEffortChoices,
  computeEffortAvailability,
  effortHeadlineLabel,
  effortNote,
  effortOptionsForModel,
  effortVisualTier,
  reasoningForModel,
  shortEffortCaption,
  type EffortChoice,
} from './effortHelpers';
import { sourceChannel } from './modelChannels';
import {
  modelCombination,
  modelSource,
  modelSourceLabel,
  shortModelName,
  useModelPreferences,
  type ModelSource,
} from './modelPreferences';
import type { useNativeModels } from './nativeModels';
import { controlsForModel, hasRuntimeControls, type RuntimeControlPatch } from './runtimeControls';
import { modelDefault, modelTerm } from './runtimeModel';
import type { AgentInstance, InstanceWrite, RuntimeOption } from './types';
import { useCommand } from './useCommand';

export type EffortPopoverProps = {
  api: ApiClient;
  projectId: string;
  instance: AgentInstance;
  catalog: ReturnType<typeof useNativeModels>;
  runtime?: RuntimeOption;
  source?: ModelSource;
  connected: boolean;
  pendingRestart?: boolean;
  anchor: HTMLElement | null;
  onClose: () => void;
  onSaved: (instance: AgentInstance) => void;
  onOpenModelPicker: () => void;
  onFailure: (error: ApiError) => void;
  trackSettingsCommit?: <T>(task: () => Promise<T>) => Promise<T>;
};

/**
 * Flagship nested tray-card floating effort popover anchored above the Effort pill beside Send.
 * Shows the active effort level with tier-aware ambient glow & blur-crossfade swap, clickable
 * model subtitle opening the full picker, stepped slider + micro tick rail, and independent
 * speed (`service_tier` / `fast_mode`) & workflow (`ultracode`) controls when advertised.
 */
export default function EffortPopover({
  api,
  projectId,
  instance,
  catalog,
  runtime,
  source,
  connected,
  pendingRestart = false,
  anchor,
  onClose,
  onSaved,
  onOpenModelPicker,
  onFailure,
  trackSettingsCommit,
}: EffortPopoverProps) {
  const runTrackedCommit = <T,>(task: () => Promise<T>): Promise<T> =>
    trackSettingsCommit ? trackSettingsCommit(task) : task();
  const preferences = useModelPreferences();
  const command = useCommand(onFailure);
  const [optimisticEffort, setOptimisticEffort] = useState<string | null | undefined>(undefined);
  const [optimisticControls, setOptimisticControls] = useState<RuntimeControlPatch | null>(null);
  const [previewChoice, setPreviewChoice] = useState<EffortChoice | null>(null);

  useEffect(() => {
    if (!command.locked) {
      setOptimisticEffort(undefined);
      setOptimisticControls(null);
    }
  }, [command.locked, instance.reasoning_effort, instance.service_tier, instance.fast_mode, instance.ultracode]);

  const recordedSource = source ?? modelSource(instance);
  const currentModel = instance.model ?? null;
  const savedEffort = instance.reasoning_effort ?? null;
  const displayEffort = optimisticEffort !== undefined ? optimisticEffort : savedEffort;
  const resolvedDefaultModel = catalog.value?.native_models?.current?.trim() || catalog.value?.default_model?.trim() || instance.configured_model?.trim() || null;
  const resolvedModelId = currentModel?.trim() || resolvedDefaultModel;
  const modelDisplay = resolvedModelId ? shortModelName(resolvedModelId) : modelDefault(instance.runtime);

  const resolvedDefaultEffort = catalog.value?.thinking?.current
    ?? reasoningForModel(catalog.value, catalog.items, currentModel, resolvedDefaultModel, currentModel)?.current
    ?? catalog.value?.default_thinking
    ?? null;

  const availability = computeEffortAvailability({
    catalogValue: catalog.value,
    catalogItems: catalog.items,
    catalogLoading: catalog.loading,
    catalogError: catalog.error,
    runtime,
    recordedSource,
    currentModel,
    resolvedNativeDefault: resolvedDefaultModel,
    model: currentModel,
  });

  const options = availability.kind === 'options'
    ? effortOptionsForModel(catalog.value, catalog.items, runtime, currentModel, resolvedDefaultModel, currentModel)
    : [];
  const choices = availability.kind === 'options'
    ? buildEffortChoices(options, displayEffort, resolvedDefaultEffort)
    : [];

  const activeChoiceIndex = Math.max(0, choices.findIndex(choice => choice.active));
  const activeChoice = previewChoice ?? choices[activeChoiceIndex] ?? null;

  const effectiveHeadline = previewChoice
    ? effortHeadlineLabel(previewChoice.value, previewChoice.fullLabel)
    : availability.kind === 'unsupported'
      ? '无推理'
      : (displayEffort ?? resolvedDefaultEffort)
        ? effortHeadlineLabel(displayEffort ?? resolvedDefaultEffort, activeChoice?.fullLabel)
        : availability.kind === 'options'
          ? effortHeadlineLabel(activeChoice?.value, activeChoice?.fullLabel)
          : availability.kind === 'not_integrated'
            ? '未接入'
            : '待读取';

  const usingDefault = displayEffort === null && !previewChoice;
  const disabled = !connected || command.locked || command.conflict;

  const activeControls = controlsForModel(
    catalog.value,
    catalog.items,
    currentModel,
    resolvedDefaultModel,
    currentModel,
    undefined,
    instance.runtime,
  );
  const showRuntimeControls = hasRuntimeControls(activeControls);
  const effectiveInstance = optimisticControls
    ? { ...instance, ...optimisticControls }
    : instance;

  function commitEffort(step: EffortSteppedSliderStep) {
    if (disabled || step.disabled) return;
    const nextEffort = step.value;
    if (nextEffort === savedEffort) return;

    setOptimisticEffort(nextEffort);
    const combo = modelCombination(instance, currentModel, recordedSource, nextEffort);
    const body: InstanceWrite = {
      command_id: newId('command'),
      expected_version: instance.version,
      label: instance.label,
      runtime: instance.runtime,
      model: currentModel,
      reasoning_effort: nextEffort,
    };

    command.execute(
      () => runTrackedCommit(() => api.saveInstance(projectId, instance.instance_id, body)),
      saved => {
        preferences.remember(combo);
        setOptimisticEffort(undefined);
        onSaved(saved);
      },
    );
  }

  function commitControls(patch: RuntimeControlPatch) {
    if (disabled) return;
    setOptimisticControls(prev => ({ ...(prev ?? {}), ...patch }));
    const body: InstanceWrite = {
      command_id: newId('command'),
      expected_version: instance.version,
      label: instance.label,
      runtime: instance.runtime,
      model: currentModel,
      ...(patch.service_tier !== undefined ? { service_tier: patch.service_tier } : {}),
      ...(patch.fast_mode !== undefined ? { fast_mode: patch.fast_mode } : {}),
      ...(patch.ultracode !== undefined ? { ultracode: patch.ultracode } : {}),
    };

    command.execute(
      () => runTrackedCommit(() => api.saveInstance(projectId, instance.instance_id, body)),
      saved => {
        setOptimisticControls(null);
        onSaved(saved);
      },
    );
  }

  const sliderSteps: EffortSteppedSliderStep[] = choices.map(choice => ({
    value: choice.value,
    label: effortHeadlineLabel(choice.value, choice.fullLabel),
    shortLabel: shortEffortCaption(choice.value) || choice.label,
    title: choice.title,
    disabled: choice.readOnly,
  }));

  const isInheritedNote = availability.kind === 'options' && usingDefault && !previewChoice && Boolean(resolvedDefaultEffort);
  const channelLabel = sourceChannel(recordedSource) ? modelSourceLabel(recordedSource) : undefined;
  const headlineTier = availability.kind === 'unsupported'
    ? 'off'
    : effortVisualTier(previewChoice?.value ?? displayEffort ?? resolvedDefaultEffort)
      ?? (availability.kind === 'options' ? 'mid' : undefined);
  const headlineMuted = availability.kind === 'unsupported'
    || headlineTier === 'off'
    || (availability.kind !== 'options' && !(displayEffort ?? resolvedDefaultEffort));
  const activeEffortDescription = activeChoice
    ? (isInheritedNote && !previewChoice
        ? (channelLabel ? `当前沿用 Agent 默认档位（${channelLabel}）` : '当前沿用 Agent 默认档位')
        : `${effortNote(activeChoice.value)}${channelLabel ? ` · 经由渠道「${channelLabel}」` : ''}`)
    : null;
  const saveError = command.error
    ? (command.conflict ? '配置已更新，请重新打开。' : '保存失败，请重试。')
    : null;

  return (
    <Modal
      title="思考深度"
      onClose={onClose}
      closeDisabled={command.locked}
      className="choice-popover effort-popover"
      anchor={anchor}
      anchorMinHeight={showRuntimeControls ? 204 : 164}
      anchorAlign="end"
    >
      <div className="effort-popover-card" data-tier={headlineTier}>
        <header className="effort-popover-head">
          <strong
            key={effectiveHeadline}
            className={`effort-popover-level${headlineMuted ? ' is-muted' : ''}`}
            data-tier={headlineTier}
            data-testid="effort-popover-headline"
          >
            {effectiveHeadline}
          </strong>
          <button
            type="button"
            className="effort-popover-model-link"
            onClick={() => {
              onClose();
              onOpenModelPicker();
            }}
            disabled={command.locked}
            title={`切换${modelTerm(instance.runtime)}`}
          >
            <span className="effort-popover-model-name">{modelDisplay}</span>
            <ChevronRight size={14} aria-hidden="true"/>
          </button>
        </header>

        {availability.kind === 'options' ? (
          <div className="effort-popover-slider-wrap">
            <EffortSteppedSlider
              steps={sliderSteps}
              activeIndex={activeChoiceIndex}
              disabled={disabled}
              variant="default"
              ariaLabel={`${instance.label} 思考深度`}
              onSelect={step => commitEffort(step)}
              onPreviewChange={(_step, index) => {
                setPreviewChoice(index !== null ? (choices[index] ?? null) : null);
              }}
            />
            {(command.error || command.locked || pendingRestart || activeEffortDescription) && (
              <p className={`effort-popover-note${command.error ? ' is-error' : ''}`} role={command.error ? 'alert' : undefined}>
                {saveError
                  ?? (command.locked
                    ? (optimisticControls ? '正在保存运行选项…' : '正在保存思考深度…')
                    : pendingRestart
                      ? '重启后生效'
                      : activeEffortDescription)}
              </p>
            )}
            {command.error && <ErrorDetail text={errorDetail(command.error)} summary={saveError ?? undefined}/>}
          </div>
        ) : (
          <div className={`effort-popover-status is-${availability.kind}`} role="status">
            {availability.kind === 'pending' && catalog.loading
              ? <LoaderCircle size={12} className="spin" aria-hidden="true"/>
              : <Info size={12} aria-hidden="true"/>}
            <span>{availability.text}</span>
            {availability.kind === 'pending' && availability.retry && (
              <TextButton
                disabled={!connected || catalog.loading || command.locked}
                onClick={catalog.reload}
              >
                重试
              </TextButton>
            )}
          </div>
        )}

        {showRuntimeControls && (
          <div className="effort-popover-controls-divider">
            <RuntimeControlsTray
              instance={effectiveInstance}
              controls={activeControls}
              disabled={disabled}
              variant="popover"
              onChange={commitControls}
            />
          </div>
        )}
      </div>
    </Modal>
  );
}

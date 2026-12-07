import type { ChannelModel } from '../settings/types';
import { effortLevel } from './EffortGlyph';
import { sourceChannel } from './modelChannels';
import { canonicalEffortToken, modelEffortLabel, type ModelSource } from './modelPreferences';
import type { NativeModelCatalog, NativeReasoningOptions, useNativeModels } from './nativeModels';
import type { RuntimeOption } from './types';

const HAS_CJK_EFFORT_TEXT = /[\u3400-\u9fff\uf900-\ufaff]/;

export type CatalogItems = ReturnType<typeof useNativeModels>['items'];

export type EffortChoice = {
  value: string | null;
  label: string;
  fullLabel: string;
  title: string;
  active: boolean;
  isDefault?: boolean;
  readOnly?: boolean;
};

export type EffortAvailability =
  | { kind: 'options' }
  | { kind: 'pending'; text: string; retry?: boolean }
  | { kind: 'not_integrated'; text: string }
  | { kind: 'unsupported'; text: string };

/** Short composer & slider caption for thinking effort using canonical lowercase English tokens. */
export function shortEffortCaption(value: string | null | undefined): string {
  if (value == null) return '';
  const trimmed = value.trim();
  if (!trimmed) return '';
  if (trimmed.toLowerCase() === 'native') return '';
  const canonical = canonicalEffortToken(trimmed);
  if (canonical) return canonical;
  if (trimmed.length <= 10) return trimmed;
  return `${trimmed.slice(0, 9)}…`;
}

/** Headline for the floating Effort Popover and status chips using canonical English effort tokens. */
export function effortHeadlineLabel(value: string | null | undefined, rawLabel?: string): string {
  if (value == null || !value.trim()) return 'default';
  return formatEffortDisplay(value, rawLabel);
}

export function formatEffortDisplay(value: string, rawLabel?: string): string {
  const trimmed = value.trim();
  if (!trimmed) return 'default';
  const canonical = canonicalEffortToken(trimmed);
  if (canonical) return canonical;
  if (rawLabel) {
    const labelTrimmed = rawLabel.trim();
    const labelCanonical = canonicalEffortToken(labelTrimmed);
    if (labelCanonical) return labelCanonical;
    if (labelTrimmed && labelTrimmed !== trimmed && !HAS_CJK_EFFORT_TEXT.test(labelTrimmed)) {
      return labelTrimmed;
    }
  }
  return modelEffortLabel(trimmed);
}

export type EffortVisualTier = 'off' | 'low' | 'mid' | 'high' | 'xhigh' | 'peak' | 'auto';

/** Visual ambient tier for the Effort Popover, Trigger Pill, and Stepped Slider. */
export function effortVisualTier(value: string | null | undefined): EffortVisualTier | undefined {
  if (value == null) return undefined;
  const key = value.trim().toLowerCase();
  if (!key || key === 'native' || key === 'default' || key === 'inherit') return undefined;
  if (key === 'off' || key === 'none' || key === 'disabled' || key === 'false') return 'off';
  if (key === 'auto') return 'auto';
  if (key === 'max' || key === 'ultra' || key === 'persistent' || key === 'ultrathink' || key === 'very_high') return 'peak';
  if (key === 'xhigh' || key === 'extra_high' || key === 'x-high' || key === 'extra-high') return 'xhigh';
  if (key === 'high') return 'high';
  if (key === 'medium' || key === 'med' || key === 'mid' || key === 'normal') return 'mid';
  if (key === 'minimal' || key === 'low' || key === 'min') return 'low';
  const level = effortLevel(value);
  if (level === 'off') return 'off';
  if (level === 'auto') return 'auto';
  if (level === 1) return 'low';
  if (level === 2) return 'mid';
  if (level === 3) return 'high';
  if (level === 4) return 'peak';
  return undefined;
}

/**
 * Derives native-compatible reasoning options from a configured channel model when it declares
 * `reasoning_disabled`, `custom_efforts`, or upstream `reasoning_efforts`.
 */
export function channelModelEffortOptions(model: ChannelModel | null | undefined): NativeReasoningOptions | undefined {
  if (!model) return undefined;
  if (model.reasoning_disabled === true || model.reasoning === false) {
    return { model: model.id, current: null, options: [], selectable: false };
  }
  const rawEfforts = model.custom_efforts?.length
    ? model.custom_efforts
    : model.reasoning_efforts?.length
      ? model.reasoning_efforts
      : null;
  if (!rawEfforts) return undefined;
  const seen = new Set<string>();
  const options: { value: string; label: string }[] = [];
  for (const entry of rawEfforts) {
    const trimmed = entry.trim();
    if (!trimmed || seen.has(trimmed)) continue;
    seen.add(trimmed);
    options.push({ value: trimmed, label: trimmed });
  }
  if (!options.length) return undefined;
  return {
    model: model.id,
    current: model.default_effort?.trim() || null,
    options,
    selectable: true,
  };
}

/** One short line for option tooltips; raw option value stays visible in title. */
export function effortNote(value: string | null): string {
  if (value === null) return '跟随 Agent 默认配置';
  const key = value.trim().toLowerCase();
  const notes: Record<string, string> = {
    off: '不做扩展思考',
    none: '不做扩展思考',
    disabled: '不做扩展思考',
    false: '不做扩展思考',
    auto: '由运行时自动决定思考深度',
    minimal: '最快响应',
    low: '轻量推理',
    medium: '速度与深度均衡',
    mid: '速度与深度均衡',
    normal: '速度与深度均衡',
    high: '深入推理',
    xhigh: '更深推理，耗时更长',
    extra_high: '更深推理，耗时更长',
    max: '深度上限推理，耗时更长',
    very_high: '深度上限推理，耗时更长',
    ultra: '超高强度推理（模型专属档位）',
    persistent: '持续深度推理（Codex 专属档位）',
    ultrathink: '极深思考档位',
  };
  if (key in notes) return notes[key];
  const level = effortLevel(value);
  if (level === 'off') return '不做扩展思考';
  if (level === 'auto') return '由运行时自动决定思考深度';
  if (level === 1) return '轻量推理';
  if (level === 2) return '速度与深度均衡';
  if (level === 3) return '深入推理';
  if (level === 4) return '深度上限推理，耗时更长';
  return 'Agent 默认档位';
}

export function effortBarLabel(value: string, rawLabel?: string): string {
  const short = shortEffortCaption(value);
  if (short) return short;
  return formatEffortDisplay(value, rawLabel);
}

export function reasoningForModel(
  catalogValue: NativeModelCatalog | null | undefined,
  catalogItems: CatalogItems,
  currentModel: string | null,
  resolvedNativeDefault: string | null,
  model: string | null,
  channelModel?: ChannelModel | null,
) {
  const channelThinking = channelModelEffortOptions(channelModel);
  if (channelThinking) return channelThinking;
  return (model === currentModel ? catalogValue?.thinking : null)
    ?? catalogItems.find(item => item.id === (model ?? resolvedNativeDefault))?.thinking;
}

export function metadataForModel(
  catalogItems: CatalogItems,
  recordedSource: ModelSource,
  resolvedNativeDefault: string | null,
  model: string | null,
) {
  return sourceChannel(recordedSource)
    ? undefined
    : catalogItems.find(item => item.id === (model ?? resolvedNativeDefault))?.metadata;
}

export function effortOptionsForModel(
  catalogValue: NativeModelCatalog | null | undefined,
  catalogItems: CatalogItems,
  runtime: RuntimeOption | undefined,
  currentModel: string | null,
  resolvedNativeDefault: string | null,
  model: string | null,
  channelModel?: ChannelModel | null,
): { value: string; label: string }[] {
  const channelThinking = channelModelEffortOptions(channelModel);
  if (channelThinking) return channelThinking.options;
  return reasoningForModel(catalogValue, catalogItems, currentModel, resolvedNativeDefault, model)?.options
    ?? runtime?.reasoning_efforts?.map(value => ({ value, label: value }))
    ?? [];
}

/** Never reports "unsupported" unless model metadata explicitly marks `reasoning === false` or channel marks `reasoning_disabled` (AGENTS.md §2.3). */
export function computeEffortAvailability({
  catalogValue,
  catalogItems,
  catalogLoading,
  catalogError,
  runtime,
  recordedSource,
  currentModel,
  resolvedNativeDefault,
  model,
  channelModel,
}: {
  catalogValue: NativeModelCatalog | null | undefined;
  catalogItems: CatalogItems;
  catalogLoading: boolean;
  catalogError: unknown;
  runtime: RuntimeOption | undefined;
  recordedSource: ModelSource;
  currentModel: string | null;
  resolvedNativeDefault: string | null;
  model: string | null;
  channelModel?: ChannelModel | null;
}): EffortAvailability {
  if (channelModel?.reasoning_disabled === true || channelModel?.reasoning === false) {
    return { kind: 'unsupported', text: '当前模型不支持调节思考深度' };
  }
  const options = effortOptionsForModel(catalogValue, catalogItems, runtime, currentModel, resolvedNativeDefault, model, channelModel);
  const metadata = metadataForModel(catalogItems, recordedSource, resolvedNativeDefault, model);
  const thinking = reasoningForModel(catalogValue, catalogItems, currentModel, resolvedNativeDefault, model, channelModel);

  if (options.length > 0 && metadata?.reasoning !== false && thinking?.selectable !== false) {
    return { kind: 'options' };
  }
  if (catalogError) {
    return { kind: 'pending', text: '尚未读取思考选项', retry: true };
  }
  if (metadata?.reasoning === false) {
    return { kind: 'unsupported', text: '当前模型不支持调节思考深度' };
  }
  if (thinking?.selectable === false) {
    return thinking.options.length
      ? { kind: 'not_integrated', text: '暂未接入此模型的思考深度控制' }
      : { kind: 'pending', text: '尚未读取思考选项', retry: true };
  }
  if (runtime?.reasoning_selection === 'not_integrated') {
    return { kind: 'not_integrated', text: '暂未接入此 Agent 的思考深度控制' };
  }
  if (catalogLoading) {
    return { kind: 'pending', text: '正在读取思考选项…' };
  }
  if (runtime?.reasoning_selection === 'session_config') {
    return { kind: 'pending', text: '连接会话后读取思考选项' };
  }
  return { kind: 'pending', text: '尚未读取思考选项', retry: true };
}

export function buildEffortChoices(
  options: { value: string; label: string }[],
  currentEffort: string | null,
  resolvedDefaultEffort: string | null,
): EffortChoice[] {
  if (!options.length) return [];
  const items: EffortChoice[] = [];
  const effectiveEffort = currentEffort ?? resolvedDefaultEffort;
  const matchedOption = effectiveEffort ? options.find(option => option.value === effectiveEffort) : undefined;

  if (currentEffort === null && !matchedOption) {
    items.push({
      value: null,
      label: 'default',
      fullLabel: 'default',
      title: '跟随 Agent 默认配置（未报告具体档位）',
      isDefault: true,
      active: true,
    });
  }

  if (currentEffort !== null && !options.some(option => option.value === currentEffort)) {
    const label = effortBarLabel(currentEffort);
    const fullLabel = formatEffortDisplay(currentEffort);
    items.push({
      value: currentEffort,
      label,
      fullLabel,
      title: fullLabel !== currentEffort
        ? `${fullLabel}（当前已保存，${currentEffort}）`
        : `${fullLabel}（当前已保存）`,
      active: true,
      readOnly: true,
    });
  }

  for (const option of options) {
    const label = effortBarLabel(option.value, option.label);
    const fullLabel = formatEffortDisplay(option.value, option.label);
    const isInheritedDefault = currentEffort === null && resolvedDefaultEffort === option.value;
    const rawTag = option.value && option.value !== fullLabel ? option.value : null;
    const qualifiers = [rawTag, isInheritedDefault ? 'Agent 默认' : null].filter(Boolean).join('，');
    items.push({
      value: option.value,
      label,
      fullLabel,
      isDefault: resolvedDefaultEffort === option.value,
      title: `思考深度：${fullLabel}${qualifiers ? `（${qualifiers}）` : ''} · ${effortNote(option.value)}`,
      active: currentEffort !== null ? currentEffort === option.value : isInheritedDefault,
    });
  }

  return items;
}

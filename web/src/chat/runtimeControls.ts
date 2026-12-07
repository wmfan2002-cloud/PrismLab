import type { ChannelModel } from '../settings/types';
import type { CatalogItems } from './effortHelpers';
import type { NativeModelCatalog, NativeModelControls, NativeServiceTierOption } from './nativeModels';
import type { AgentInstance } from './types';

export type RuntimeControlPatch = {
  service_tier?: string | null;
  fast_mode?: boolean | null;
  ultracode?: boolean | null;
};

function buildChannelServiceTiers(channelModel: ChannelModel): NativeServiceTierOption[] {
  const raw = channelModel.service_tiers?.map(v => v.trim()).filter(Boolean) ?? [];
  const values = raw.length > 0
    ? (raw.some(v => v.toLowerCase() === 'default' || v.toLowerCase() === 'standard') ? raw : ['default', ...raw])
    : channelModel.fast_offered
      ? ['default', 'priority']
      : [];
  const seen = new Set<string>();
  const tiers: NativeServiceTierOption[] = [];
  for (const value of values) {
    if (seen.has(value)) continue;
    seen.add(value);
    tiers.push({ value, label: serviceTierDisplayLabel(value) });
  }
  return tiers;
}

/**
 * Resolves model-specific, catalog-level, or channel-advertised runtime controls
 * (`service_tiers`, `fast_mode_supported`, `ultracode_supported`).
 * Strictly returns `undefined` when the runtime/model does not advertise any controls (`AGENTS.md §2.3`).
 */
export function controlsForModel(
  catalogValue: NativeModelCatalog | null | undefined,
  catalogItems: CatalogItems,
  currentModel: string | null,
  resolvedNativeDefault: string | null,
  model: string | null,
  channelModel?: ChannelModel | null,
  runtime?: string | null,
): NativeModelControls | undefined {
  const targetId = model ?? resolvedNativeDefault;
  const itemControls = targetId
    ? catalogItems.find(item => item.id === targetId)?.controls
    : undefined;
  const baseControls = model === currentModel
    ? (itemControls ?? catalogValue?.controls)
    : itemControls;
  const effectiveRuntime = (runtime ?? catalogValue?.runtime?.runtime ?? '').trim().toLowerCase();

  if (effectiveRuntime === 'claude') {
    const ultracodeSupported = channelModel?.reasoning_disabled === true ? false : true;
    const fastModeSupported = Boolean(
      baseControls?.fast_mode_supported
      || catalogValue?.controls?.fast_mode_supported
      || channelModel?.fast_mode
      || channelModel?.fast_offered,
    );
    const channelTiers = channelModel?.service_tiers?.length ? buildChannelServiceTiers(channelModel) : undefined;
    const serviceTiers = channelTiers?.length ? channelTiers : baseControls?.service_tiers;
    const merged: NativeModelControls = {
      ...(baseControls ?? {}),
      ...(serviceTiers?.length ? { service_tiers: serviceTiers, default_service_tier: baseControls?.default_service_tier ?? 'default' } : {}),
      ...(fastModeSupported ? {
        fast_mode_supported: true,
        default_fast_mode: baseControls?.default_fast_mode ?? catalogValue?.controls?.default_fast_mode ?? false,
      } : { fast_mode_supported: false }),
      ...(ultracodeSupported ? {
        ultracode_supported: true,
        default_ultracode: baseControls?.default_ultracode ?? catalogValue?.controls?.default_ultracode ?? false,
      } : { ultracode_supported: false }),
    };
    return hasRuntimeControls(merged) ? merged : undefined;
  }

  if (effectiveRuntime === 'codex') {
    if (channelModel?.fast_offered || channelModel?.service_tiers?.length) {
      const channelTiers = buildChannelServiceTiers(channelModel);
      if (channelTiers.length > 0) {
        return {
          ...(baseControls ?? {}),
          service_tiers: channelTiers,
          default_service_tier: baseControls?.default_service_tier ?? 'default',
        };
      }
    }
    return baseControls;
  }

  if (channelModel && (channelModel.service_tiers?.length || channelModel.fast_mode || channelModel.fast_offered)) {
    const channelTiers = channelModel.service_tiers?.length ? buildChannelServiceTiers(channelModel) : undefined;
    const merged: NativeModelControls = {
      ...(baseControls ?? {}),
      ...(channelTiers?.length ? { service_tiers: channelTiers, default_service_tier: baseControls?.default_service_tier ?? 'default' } : {}),
      ...(channelModel.fast_mode || channelModel.fast_offered ? {
        fast_mode_supported: true,
        default_fast_mode: baseControls?.default_fast_mode ?? false,
      } : {}),
    };
    return hasRuntimeControls(merged) ? merged : baseControls;
  }

  return baseControls;
}

export function hasRuntimeControls(controls: NativeModelControls | null | undefined): boolean {
  if (!controls) return false;
  return Boolean(
    (controls.service_tiers && controls.service_tiers.length > 0)
    || controls.fast_mode_supported
    || controls.ultracode_supported,
  );
}

export function effectiveServiceTier(
  instance: Pick<AgentInstance, 'service_tier'> | undefined,
  controls: NativeModelControls | undefined,
): string | null {
  if (controls) {
    if (!controls.service_tiers?.length) return null;
    return instance?.service_tier ?? controls.default_service_tier ?? 'default';
  }
  return instance?.service_tier ?? null;
}

export function effectiveFastMode(
  instance: Pick<AgentInstance, 'fast_mode'> | undefined,
  controls: NativeModelControls | undefined,
): boolean {
  if (controls) {
    if (!controls.fast_mode_supported) return false;
    return Boolean(instance?.fast_mode ?? controls.default_fast_mode ?? false);
  }
  return instance?.fast_mode === true;
}

export function effectiveUltracode(
  instance: Pick<AgentInstance, 'ultracode'> | undefined,
  controls: NativeModelControls | undefined,
): boolean {
  if (controls) {
    if (!controls.ultracode_supported) return false;
    return Boolean(instance?.ultracode ?? controls.default_ultracode ?? false);
  }
  return instance?.ultracode === true;
}

export function serviceTierSpeedKind(value: string | null | undefined): 'fast' | 'ultrafast' | null {
  const key = (value ?? '').trim().toLowerCase();
  if (key === 'ultrafast') return 'ultrafast';
  if (key === 'priority' || key === 'fast') return 'fast';
  return null;
}

export function serviceTierDisplayLabel(
  value: string,
  options?: readonly NativeServiceTierOption[],
): string {
  const key = value.trim().toLowerCase();
  if (key === 'default' || key === 'standard') return '默认';
  if (key === 'priority' || key === 'fast') return '快速';
  if (key === 'ultrafast') return '极速';
  if (key === 'flex') return 'Flex';
  const matched = options?.find(option => option.value === value)?.label;
  if (matched) {
    const matchedKey = matched.trim().toLowerCase();
    if (matchedKey === 'default' || matchedKey === 'standard') return '默认';
    if (matchedKey === 'fast' || matchedKey === 'priority') return '快速';
    if (matchedKey === 'ultrafast') return '极速';
    return matched;
  }
  return value;
}

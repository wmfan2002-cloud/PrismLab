import type { RuntimeOption } from './types';

export function modelTerm(runtime: string | undefined): string {
  return runtime === 'amp' ? '运行档位' : '模型';
}

export function effectiveInstanceModel(
  instance?: { model?: string | null; configured_model?: string | null } | null,
  fallbackModel?: string | null,
): string | null {
  const explicit = instance?.model?.trim();
  if (explicit) return explicit;
  const fallback = fallbackModel?.trim();
  if (fallback) return fallback;
  const configured = instance?.configured_model?.trim();
  return configured || null;
}

export function modelDefault(runtime: string | undefined, configuredModel?: string | null): string {
  const concrete = configuredModel?.trim();
  if (concrete) return concrete;
  return runtime === 'amp' ? '桥接默认档位' : '默认模型';
}

export function displayInstanceModel(
  instance?: { runtime?: string; model?: string | null; configured_model?: string | null } | null,
  fallbackModel?: string | null,
): string {
  return effectiveInstanceModel(instance, fallbackModel) ?? modelDefault(instance?.runtime);
}

export const AMP_MODE_HINT = '选择 Amp 的运行档位（如 medium、high 或已加载的插件档位），底层模型由 Amp 决定。';

/** Older services only advertise command-line models; session configuration is explicit opt-in. */
export function runtimeAllowsModel(option: RuntimeOption | undefined, fallback = false): boolean {
  if (!option) return fallback;
  return option.model_selection ? option.model_selection !== 'none' : option.model_arguments;
}

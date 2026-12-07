import type { ChannelModel } from './types';

// Keep these limits aligned with agent_config/validation.rs (UTF-8 bytes, not JavaScript string length).
export const CHANNEL_MODEL_LIMIT = 5000;
export const CHANNEL_MODEL_ID_BYTES = 256;
export const CHANNEL_TEXT_BYTES = 160;
export const EFFORT_LEVELS = ['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max', 'ultra'] as const;
const encoder = new TextEncoder();
const CONTROL = /[\u0000-\u001f\u007f-\u009f]/;
const EDGE_WHITESPACE = /^\p{White_Space}|\p{White_Space}$/u;

export function utf8ByteLength(value: string): number {
  return encoder.encode(value).length;
}

export function channelTextBytesProblem(value: string, label: string): string | null {
  if (encoder.encode(value).length > CHANNEL_TEXT_BYTES) {
    return `${label}最多 ${CHANNEL_TEXT_BYTES} 个 UTF-8 字节。`;
  }
  return null;
}

export function channelModelIdProblem(value: string): string | null {
  if (!value || EDGE_WHITESPACE.test(value)) return '模型 ID 不能为空或带首尾空白。';
  if (CONTROL.test(value)) return '模型 ID 不能包含换行或控制字符。';
  if (encoder.encode(value).length > CHANNEL_MODEL_ID_BYTES) return `模型 ID 最多 ${CHANNEL_MODEL_ID_BYTES} 个 UTF-8 字节。`;
  return null;
}

export function channelModelsProblem(models: ChannelModel[], defaultModel: string | null): string | null {
  if (models.length > CHANNEL_MODEL_LIMIT) return `每个渠道最多保存 ${CHANNEL_MODEL_LIMIT} 个模型，当前有 ${models.length} 个。`;
  const ids = new Set<string>();
  for (const model of models) {
    const invalid = channelModelIdProblem(model.id); if (invalid) return invalid;
    if (ids.has(model.id)) return '模型列表中有重复 ID。';
    ids.add(model.id);
  }
  return defaultModel === null ? null : channelModelIdProblem(defaultModel);
}

/**
 * Merges newly fetched/imported models into an existing channel model list:
 * - Refreshes upstream-discovered metadata on existing entries while preserving user overrides
 *   (`custom_efforts`, `reasoning_disabled`, `fast_offered`).
 * - Appends new models up to `limit` (`CHANNEL_MODEL_LIMIT`).
 */
export function mergeImportedModels(
  existing: ChannelModel[],
  imported: ChannelModel[],
  limit = CHANNEL_MODEL_LIMIT,
): { models: ChannelModel[]; addedCount: number; updatedCount: number; skippedCapCount: number } {
  const merged = existing.map(item => ({ ...item }));
  const indexById = new Map<string, number>();
  merged.forEach((item, index) => indexById.set(item.id, index));

  let addedCount = 0;
  let updatedCount = 0;
  let skippedCapCount = 0;

  for (const incoming of imported) {
    const existingIndex = indexById.get(incoming.id);
    if (existingIndex !== undefined) {
      const current = merged[existingIndex];
      merged[existingIndex] = {
        ...current,
        label: current.label ?? incoming.label,
        observed_at: incoming.observed_at ?? current.observed_at,
        ...(incoming.reasoning !== undefined ? { reasoning: incoming.reasoning } : {}),
        ...(incoming.reasoning_efforts !== undefined ? { reasoning_efforts: incoming.reasoning_efforts } : {}),
        ...(incoming.default_effort !== undefined ? { default_effort: incoming.default_effort } : {}),
        ...(incoming.service_tiers !== undefined ? { service_tiers: incoming.service_tiers } : {}),
        ...(incoming.fast_mode !== undefined ? { fast_mode: incoming.fast_mode } : {}),
        ...(incoming.context_window !== undefined ? { context_window: incoming.context_window } : {}),
        ...(incoming.max_output_tokens !== undefined ? { max_output_tokens: incoming.max_output_tokens } : {}),
        // Preserve user customization overrides.
        ...(current.custom_efforts !== undefined ? { custom_efforts: current.custom_efforts } : {}),
        ...(current.reasoning_disabled !== undefined ? { reasoning_disabled: current.reasoning_disabled } : {}),
        ...(current.fast_offered !== undefined ? { fast_offered: current.fast_offered } : {}),
      };
      updatedCount += 1;
    } else if (merged.length < limit) {
      indexById.set(incoming.id, merged.length);
      merged.push({ ...incoming });
      addedCount += 1;
    } else {
      skippedCapCount += 1;
    }
  }

  return { models: merged, addedCount, updatedCount, skippedCapCount };
}

type BatchEntry = { line: number; id: string; status: 'new' | 'duplicate' | 'invalid'; reason?: string; sensitive?: boolean };
export function previewChannelModels(text: string, existing: ChannelModel[], privateKey = '') {
  const ids = new Set(existing.map(model => model.id)); const entries: BatchEntry[] = []; const additions: ChannelModel[] = [];
  // A model ID may contain spaces or commas. Only line boundaries separate entries; trim edge whitespace per line.
  for (const [index, rawLine] of text.split(/\r\n|\n|\r/).entries()) {
    const id = rawLine.trim();
    if (!id) continue;
    const sensitive = !!privateKey && id.includes(privateKey);
    const reason = sensitive ? '模型 ID 不能包含 API 密钥。' : channelModelIdProblem(id);
    if (reason) entries.push({ line: index + 1, id, status: 'invalid', reason, sensitive });
    else if (ids.has(id)) entries.push({ line: index + 1, id, status: 'duplicate' });
    else {
      ids.add(id); entries.push({ line: index + 1, id, status: 'new' });
      additions.push({ id, label: null, origin: 'manual', observed_at: null });
    }
  }
  const total = existing.length + additions.length;
  const limitProblem = total > CHANNEL_MODEL_LIMIT ? `合计 ${total} 个模型，超过 ${CHANNEL_MODEL_LIMIT} 个上限，请减少 ${total - CHANNEL_MODEL_LIMIT} 个。` : null;
  return { entries, additions, duplicates: entries.filter(entry => entry.status === 'duplicate').length,
    errors: entries.filter(entry => entry.status === 'invalid').length + (limitProblem ? 1 : 0), limitProblem };
}

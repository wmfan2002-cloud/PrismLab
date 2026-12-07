import { useSyncExternalStore } from 'react';
import type { AttemptObservation } from '../api';
import type { AgentInstance } from './types';

/** A launch observation is historical evidence, never a freshness check of the current native configuration. */
export type ModelSource = { key: string; label: string; evidence: 'native' | 'last_run' | 'configured' | 'written' | 'unknown'; channelId?: string; channelVersion?: string };
export type ModelCombination = { key: string; runtime: string; agentLabel: string; model: string | null; source: ModelSource; effort: string; effortInherited?: boolean; channelModel?: string };
type Preferences = { favorites: ModelCombination[]; recent: ModelCombination[] };
const KEY = 'prismlab:model-combinations:v1';
const EMPTY: Preferences = { favorites: [], recent: [] };
let cached: Preferences | null = null;
let cachedRaw: string | null | undefined;
const listeners = new Set<() => void>();

/** Source comes from a recorded launch, never from the model name or a vendor prefix. */
export function modelSource(instance: AgentInstance, observation?: AttemptObservation | null): ModelSource {
  if (observation?.attribution === 'lab_channel' && observation.channel_id) return {
    key: `channel:${observation.channel_id}:${observation.channel_version ?? ''}`,
    label: observation.channel_label ?? observation.channel_id, evidence: 'last_run', channelId: observation.channel_id, channelVersion: observation.channel_version ?? undefined,
  };
  if (observation && ['no_lab_channel', 'private_profile'].includes(observation.attribution)) return {
    key: `native:${instance.instance_id}:${observation.source_kind}`, label: observation.attribution === 'private_profile' ? '实例原生配置' : '原生配置', evidence: 'last_run',
  };
  if (observation && ['drifted', 'channel_changed'].includes(observation.attribution)) return { key: `unverified:${instance.instance_id}`, label: '启动时来源有变更，待核对', evidence: 'unknown' };
  if (instance.runtime === 'droid' && observation?.attribution === 'unknown') return { key: `unverified:${instance.instance_id}`, label: '配置来源待核对', evidence: 'unknown' };
  return { key: `native:${instance.instance_id}`, label: 'Agent 原生配置', evidence: 'native' };
}

export function modelSourceLabel(source: ModelSource) {
  if (source.evidence === 'native') return source.label;
  const prefix = { last_run: '上次运行来源', configured: '已配置渠道', written: '曾写入渠道', unknown: '来源待核对' }[source.evidence];
  return source.label === '配置来源待核对' ? source.label : `${prefix} · ${source.label}`;
}

export function modelCombination(instance: AgentInstance, model: string | null, source: ModelSource, effort: string | null = instance.reasoning_effort ?? null, channelModel?: string): ModelCombination {
  const selected = effort ?? 'native';
  // Old favorites used "native" for inheritance. A native ACP value with
  // that spelling keeps its own identity instead of clearing the override.
  const identity = [instance.runtime, model, source.key, effort === 'native' ? { value: effort } : selected];
  if (channelModel !== undefined) identity.push(channelModel);
  return { key: JSON.stringify(identity), runtime: instance.runtime, agentLabel: instance.runtime_label ?? instance.runtime, model, source, effort: selected, effortInherited: effort === null, ...(channelModel === undefined ? {} : { channelModel }) };
}

export function modelCombinationEffort(item: ModelCombination): string | null { return (item.effortInherited ?? item.effort === 'native') ? null : item.effort; }
const CANONICAL_EFFORT_TOKENS: Record<string, string> = {
  off: 'off',
  none: 'none',
  disabled: 'off',
  minimal: 'minimal',
  low: 'low',
  medium: 'medium',
  med: 'medium',
  mid: 'medium',
  high: 'high',
  xhigh: 'xhigh',
  max: 'max',
  ultra: 'ultra',
  persistent: 'persistent',
  ultrathink: 'ultrathink',
  auto: 'auto',
  default: 'default',
};

/** Maps a thinking/reasoning effort value or alias to its canonical lowercase English token. */
export function canonicalEffortToken(effort: string | null | undefined): string | null {
  if (effort == null) return null;
  const trimmed = effort.trim();
  if (!trimmed) return null;
  const key = trimmed.toLowerCase();
  return CANONICAL_EFFORT_TOKENS[key] ?? null;
}

export function modelEffortLabel(effort: string | null | undefined) {
  if (effort == null) return '沿用原生';
  const trimmed = effort.trim();
  if (!trimmed) return 'default';
  return canonicalEffortToken(trimmed) ?? trimmed;
}

function valid(value: unknown): value is ModelCombination {
  if (!value || typeof value !== 'object') return false;
  const item = value as ModelCombination;
  return typeof item.key === 'string' && typeof item.runtime === 'string' && typeof item.agentLabel === 'string' && (item.model === null || typeof item.model === 'string') && (item.channelModel === undefined || typeof item.channelModel === 'string') && typeof item.effort === 'string' && new TextEncoder().encode(item.effort).length <= 128 && !/\p{Cc}/u.test(item.effort) && (item.effortInherited === undefined || typeof item.effortInherited === 'boolean') && !!item.source && typeof item.source.key === 'string' && typeof item.source.label === 'string';
}
/** Older preferences used `verified` for launch attribution. Keep their identity, but never promote it to freshness. */
function historical(item: ModelCombination): ModelCombination {
  const source = item.source;
  return { ...item, source: { key: source.key, label: source.label, evidence: ['native', 'last_run', 'configured', 'written'].includes(source.evidence) ? source.evidence : 'unknown', ...(typeof source.channelId === 'string' ? { channelId: source.channelId } : {}), ...(typeof source.channelVersion === 'string' ? { channelVersion: source.channelVersion } : {}) } };
}
function snapshot() {
  try {
    const raw = localStorage.getItem(KEY);
    if (cached && raw === cachedRaw) return cached;
    cachedRaw = raw;
    const stored = JSON.parse(raw ?? 'null') as Preferences | null;
    cached = stored && Array.isArray(stored.favorites) && Array.isArray(stored.recent) ? { favorites: stored.favorites.filter(valid).map(historical).slice(0, 100), recent: stored.recent.filter(valid).map(historical).slice(0, 12) } : EMPTY;
  } catch { cached ??= EMPTY; }
  return cached;
}
function save(value: Preferences) {
  cached = value;
  try { cachedRaw = JSON.stringify(value); localStorage.setItem(KEY, cachedRaw); } catch { /* Preferences remain usable for this window. */ }
  listeners.forEach(listener => listener());
}
export function useModelPreferences() {
  const preferences = useSyncExternalStore(listener => { listeners.add(listener); return () => listeners.delete(listener); }, snapshot, () => EMPTY);
  return {
    ...preferences,
    remember(item: ModelCombination) { const current = snapshot(); save({ ...current, recent: [item, ...current.recent.filter(value => value.key !== item.key)].slice(0, 12) }); },
    toggle(item: ModelCombination) { const current = snapshot(); save({ ...current, favorites: current.favorites.some(value => value.key === item.key) ? current.favorites.filter(value => value.key !== item.key) : [...current.favorites, item] }); },
  };
}

/** A compact identity, retaining meaningful model variant suffixes. Full id is always available in title/details. */
export function shortModelName(model: string | null | undefined) {
  if (!model) return '原生模型';
  const name = model.split('/').at(-1) || model;
  return name.replace(/^claude-/i, 'Claude ').replace(/^gpt-/i, 'GPT ').replace(/-/g, ' ');
}

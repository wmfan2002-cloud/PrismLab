import { useCallback, useEffect, useState } from 'react';
import { asConfigError, type AgentConfigApi } from '../settings/api';
import { incompatibility } from '../settings/labels';
import type { ChannelView, ConfigRuntime } from '../settings/types';
import type { ModelSource } from './modelPreferences';

export function modelWriter(runtime: string): ConfigRuntime | null { return ['claude', 'codex', 'opencode', 'pi', 'kimi', 'qwen', 'codebuddy', 'copilot', 'droid', 'grok-build', 'dsh'].includes(runtime) ? runtime as ConfigRuntime : null; }
export function channelModelId(runtime: string, model: string) { return runtime === 'droid' ? `custom:prismlab/${model}` : runtime === 'opencode' || runtime === 'pi' || runtime === 'copilot' || runtime === 'grok-build' || runtime === 'dsh' ? `prismlab/${model}` : runtime === 'kimi' ? 'prismlab' : model; }
export function channelSource(channel: Pick<ChannelView, 'id' | 'version' | 'name'>, evidence: 'configured' | 'written' = 'configured'): ModelSource {
  return { key: `channel:${channel.id}:${channel.version}`, label: channel.name, evidence, channelId: channel.id, channelVersion: channel.version };
}
/** v1 favorites only had a key. Read its final version segment without guessing a provider from a model prefix. */
export function sourceChannel(source: ModelSource): { id: string; version?: string } | null {
  if (source.channelId) return { id: source.channelId, version: source.channelVersion };
  if (!source.key.startsWith('channel:')) return null;
  const reference = source.key.slice(8); const split = reference.lastIndexOf(':');
  return split > 0 ? { id: reference.slice(0, split), version: reference.slice(split + 1) || undefined } : null;
}
export function configuredChannelModels(runtime: string, channels: ChannelView[]) {
  const writer = modelWriter(runtime); if (!writer) return [];
  return channels.flatMap(channel => {
    const models = [...channel.models];
    if (channel.default_model && !models.some(model => model.id === channel.default_model)) models.unshift({ id: channel.default_model, label: null, origin: 'manual', observed_at: null });
    return models.filter(model => !incompatibility(writer, { ...channel, default_model: model.id })).map(model => ({ channel, model }));
  });
}

export function useModelChannels(api: AgentConfigApi | undefined, connected: boolean) {
  const [state, setState] = useState<{ api: AgentConfigApi; channels: ChannelView[]; loading: boolean; error: string } | null>(null);
  const [revision, setRevision] = useState(0); const reload = useCallback(() => setRevision(value => value + 1), []);
  useEffect(() => {
    if (!api || !connected) return;
    let alive = true;
    setState(previous => ({ api, channels: previous?.api === api ? previous.channels : [], loading: true, error: '' }));
    api.channels().then(page => { if (alive) setState({ api, channels: page.items, loading: false, error: '' }); })
      .catch(error => { if (alive) setState(previous => ({ api, channels: previous?.api === api ? previous.channels : [], loading: false, error: asConfigError(error).message })); });
    return () => { alive = false; };
  }, [api, connected, revision]);
  return { channels: state?.api === api ? state?.channels ?? [] : [], loading: !!api && connected && (state?.api !== api || state.loading), error: state?.api === api ? state?.error ?? '' : '', reload };
}

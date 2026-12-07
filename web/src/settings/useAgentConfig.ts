import { useCallback, useEffect, useRef, useState } from 'react';
import { subscribeServiceEvent } from '../events/serviceEventStream';
import { asConfigError, type AgentConfigApi, type AgentConfigError } from './api';
import type { AppliedView, Catalog, ChannelView, ChannelWriteReceipt, ConfigRuntime, DeleteChannelReceipt, Detections, Preset } from './types';

export type ServiceState =
  | { kind: 'loading' }
  | { kind: 'starting'; attempts: number }
  | { kind: 'unavailable'; reason?: string; message: string }
  | { kind: 'not_configured'; message: string }
  | { kind: 'failed'; error: AgentConfigError }
  | { kind: 'ready' };

export type ConfigData = { catalog: Catalog; presets: Preset[]; channels: ChannelView[]; applied: Partial<Record<ConfigRuntime, AppliedView>>; detections: Detections };

const RETRY_STEP = 1000;
const RETRY_MAX = 5000;

export function writerRuntimes(catalog: Catalog): ConfigRuntime[] {
  return [...new Set(catalog.agents.flatMap(agent => agent.config_writer === 'none' ? [] : [agent.config_writer]))];
}

/**
 * Reads the whole user-level configuration. While the service is still initializing (503 `agent_config_starting`) it
 * retries on its own with a short, bounded back-off; a failed initialization (`agent_config_unavailable`) is final for
 * this Lab process and is shown with its non-sensitive reason, without retrying.
 */
export function useAgentConfig(api: AgentConfigApi, active: boolean, onFailure?: (error: AgentConfigError) => void) {
  const [state, setState] = useState<ServiceState>({ kind: 'loading' });
  const [data, setData] = useState<ConfigData | null>(null); const [reading, setReading] = useState(false);
  const attempts = useRef(0); const timer = useRef(0); const current = useRef(api); current.current = api;
  const lifetime = useRef(0); const enabled = useRef(false); const latestLoad = useRef(0);
  const channelRead = useRef(0); const appliedRead = useRef<Record<ConfigRuntime, number>>({ claude: 0, codex: 0, opencode: 0, pi: 0, kimi: 0, qwen: 0, codebuddy: 0, copilot: 0, droid: 0, 'grok-build': 0, dsh: 0 }); const detectionRead = useRef(0);
  const [refreshErrors, setRefreshErrors] = useState<Partial<Record<'channels' | ConfigRuntime, AgentConfigError>>>({});
  const failure = useRef(onFailure); failure.current = onFailure;
  const load = useCallback(async () => {
    if (!enabled.current || current.current !== api) return;
    const generation = lifetime.current; const request = ++latestLoad.current; const channelsAt = ++channelRead.current; const detectionsAt = ++detectionRead.current;
    const appliedAt = Object.fromEntries(Object.keys(appliedRead.current).map(key => { const runtime = key as ConfigRuntime; return [runtime, ++appliedRead.current[runtime]]; })) as Record<ConfigRuntime, number>;
    const valid = () => enabled.current && lifetime.current === generation && current.current === api && latestLoad.current === request;
    window.clearTimeout(timer.current); setReading(true);
    try {
      const [catalog, presets, channels, detections] = await Promise.all([api.catalog(), api.presets(), api.channels(), api.detections()]);
      if (!valid()) return;
      const runtimes = writerRuntimes(catalog);
      const results = await Promise.allSettled(runtimes.map(runtime => api.applied(runtime)));
      if (!valid()) return;
      const applied: Partial<Record<ConfigRuntime, AppliedView>> = {};
      const errors: Partial<Record<ConfigRuntime, AgentConfigError>> = {};
      results.forEach((result, index) => {
        if (result.status === 'fulfilled') applied[runtimes[index]] = result.value;
        else { const error = asConfigError(result.reason); errors[runtimes[index]] = error; failure.current?.(error); }
      });
      if (!valid()) return;
      attempts.current = 0;
      setData(previous => ({ catalog, presets: presets.items,
        channels: previous && channelRead.current !== channelsAt ? previous.channels : channels.items,
        applied: Object.fromEntries(runtimes.map(runtime => [runtime, previous && (appliedRead.current[runtime] !== appliedAt[runtime] || errors[runtime]) ? previous.applied[runtime] : applied[runtime]])),
        detections: previous && detectionRead.current !== detectionsAt ? previous.detections : detections,
      }));
      setRefreshErrors(previous => ({ ...errors, ...Object.fromEntries(Object.entries(previous).filter(([area]) => area === 'channels' ? channelRead.current !== channelsAt : appliedRead.current[area as ConfigRuntime] !== appliedAt[area as ConfigRuntime])) }));
      setState({ kind: 'ready' });
    } catch (error) {
      if (!valid()) return;
      const next = asConfigError(error);
      if (next.code === 'agent_config_starting') {
        attempts.current += 1; setState({ kind: 'starting', attempts: attempts.current });
        const hidden = typeof document !== 'undefined' && (document.visibilityState === 'hidden' || document.hidden === true);
        if (!hidden) {
          timer.current = window.setTimeout(() => {
            if (valid() && (typeof document === 'undefined' || (document.visibilityState !== 'hidden' && !document.hidden))) {
              void load();
            }
          }, Math.min(RETRY_STEP * attempts.current, RETRY_MAX));
        }
      } else if (next.code === 'agent_config_unavailable') setState({ kind: 'unavailable', reason: next.reason, message: next.message });
      else if (next.code === 'agent_config_not_configured') setState({ kind: 'not_configured', message: next.message });
      else { setState({ kind: 'failed', error: next }); failure.current?.(next); }
    } finally { if (valid()) setReading(false); }
  }, [api]);
  useEffect(() => {
    lifetime.current++; enabled.current = active;
    if (active) void load(); else setReading(false);
    return () => { enabled.current = false; lifetime.current++; window.clearTimeout(timer.current); };
  }, [load, active]);
  const isStarting = state.kind === 'starting';
  useEffect(() => {
    if (!active || !isStarting) return;
    const wake = () => {
      if (typeof document !== 'undefined' && (document.visibilityState === 'hidden' || document.hidden === true)) {
        window.clearTimeout(timer.current);
        return;
      }
      void load();
    };
    const unsubService = subscribeServiceEvent('service', wake);
    const unsubAgents = subscribeServiceEvent('agents', wake);
    const unsubResync = subscribeServiceEvent('resync', wake);
    document.addEventListener('visibilitychange', wake);
    return () => {
      unsubService();
      unsubAgents();
      unsubResync();
      document.removeEventListener('visibilitychange', wake);
    };
  }, [active, isStarting, load]);

  /** Returns the refreshed list, or undefined when it could not be read (the caller keeps what it shows). */
  const refreshChannels = useCallback(async (): Promise<ChannelView[] | undefined> => {
    if (!enabled.current || current.current !== api) return undefined;
    const generation = lifetime.current; const request = ++channelRead.current;
    const valid = () => enabled.current && lifetime.current === generation && current.current === api && channelRead.current === request;
    try { const channels = await api.channels(); if (!valid()) return undefined; setData(previous => previous && { ...previous, channels: channels.items }); setRefreshErrors(previous => ({ ...previous, channels: undefined })); return channels.items; }
    catch (error) { if (valid()) { const next = asConfigError(error); setRefreshErrors(previous => ({ ...previous, channels: next })); failure.current?.(next); } return undefined; }
  }, [api]);
  const refreshApplied = useCallback(async (runtime: ConfigRuntime) => {
    if (!enabled.current || current.current !== api) return;
    const generation = lifetime.current; const request = ++appliedRead.current[runtime];
    const valid = () => enabled.current && lifetime.current === generation && current.current === api && appliedRead.current[runtime] === request;
    try { const applied = await api.applied(runtime); if (valid()) { setData(previous => previous && { ...previous, applied: { ...previous.applied, [runtime]: applied } }); setRefreshErrors(previous => ({ ...previous, [runtime]: undefined })); } }
    catch (error) { if (valid()) { const next = asConfigError(error); setRefreshErrors(previous => ({ ...previous, [runtime]: next })); failure.current?.(next); } }
  }, [api]);
  const setDetections = useCallback((detections: Detections) => { detectionRead.current++; setData(previous => previous && { ...previous, detections }); }, []);
  // A committed receipt is authoritative even when the subsequent list refresh fails. It also supersedes older reads.
  const acceptChannel = useCallback(({ channel }: ChannelWriteReceipt) => {
    channelRead.current++;
    setData(previous => { if (!previous) return previous; const old = previous.channels.find(item => item.id === channel.id); if (old && BigInt(old.version) > BigInt(channel.version)) return previous;
      return { ...previous, channels: old ? previous.channels.map(item => item.id === channel.id ? channel : item) : [...previous.channels, channel] }; });
  }, []);
  const acceptDelete = useCallback((receipt: DeleteChannelReceipt) => { channelRead.current++; setData(previous => previous && { ...previous, channels: previous.channels.filter(item => item.id !== receipt.channel_id || BigInt(item.version) > BigInt(receipt.deleted_version)) }); }, []);
  return { state, data, reading, refreshErrors, reload: load, refreshChannels, refreshApplied, setDetections, acceptChannel, acceptDelete };
}

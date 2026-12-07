import { useCallback, useEffect, useRef, useState } from 'react';
import { asApiError, type ApiClient, type ApiError } from '../api';
import type { AgentInstance, RuntimeOption } from './types';

export type NativeServiceTierOption = {
  value: string;
  label: string;
  description?: string | null;
};
export type NativeModelControls = {
  service_tiers?: NativeServiceTierOption[];
  default_service_tier?: string | null;
  fast_mode_supported?: boolean;
  default_fast_mode?: boolean | null;
  ultracode_supported?: boolean;
  default_ultracode?: boolean | null;
};
export type NativeModelMetadata = { source: 'native_config' | 'native_cache'; context_tokens?: number; output_tokens?: number; inputs?: string[]; tool_call?: boolean; reasoning?: boolean };
export type NativeModelChoice = { id: string; label: string; source: 'native_alias' | 'native_config' | 'native_cache' | 'native_session'; detail: string; thinking?: NativeReasoningOptions | null; metadata?: NativeModelMetadata; controls?: NativeModelControls };
export type NativeModelItem = NativeModelChoice;
export type NativeReasoningOptions = { model: string | null; current: string | null; options: { value: string; label: string }[]; selectable: boolean };
export type NativeModelOptions = { current: string | null; options: { id: string; label: string }[]; source: 'config_options' | 'session_models'; selectable: boolean };
export type AcpAgentInfo = { protocol_version: number; load_session: boolean; resume_session: boolean; prompt_image: boolean; prompt_audio: boolean; prompt_embedded_context: boolean; mcp_http: boolean; mcp_sse: boolean; auth_methods: string[]; auth_method_details?: import('./types').NativeAuthMethod[]; supports_logout?: boolean; agent_name: string | null; agent_version: string | null };
export type NativeModelCatalog = { runtime: RuntimeOption; items: NativeModelChoice[]; default_model: string | null; /** The thinking level the Agent's own configuration sets, where it says. */ default_thinking?: string | null; notices: string[]; thinking?: NativeReasoningOptions | null; native_models?: NativeModelOptions | null; controls?: NativeModelControls; acp_agent?: AcpAgentInfo | null };

/** Display only the supplied model facts; thinking menus and actual tool permissions remain separate. */
export function nativeModelMetadataText(metadata?: NativeModelMetadata) {
  if (!metadata) return '';
  const tokens = (value: number) => value < 1000 ? String(value) : `${Number((value / 1000).toFixed(1))}K`;
  const inputs: Record<string, string> = { text: '文本', image: '图像', audio: '音频', video: '视频' };
  return [metadata.context_tokens !== undefined && `上下文 ${tokens(metadata.context_tokens)}`, metadata.output_tokens !== undefined && `输出 ${tokens(metadata.output_tokens)}`,
    metadata.inputs?.length && `${metadata.inputs.map(value => inputs[value] ?? value).join('/')}输入`, metadata.tool_call === true && '工具调用', metadata.tool_call === false && '无工具调用', metadata.reasoning === true && '推理', metadata.reasoning === false && '无推理'].filter(Boolean).join(' · ');
}
type Cache = { value?: NativeModelCatalog; pending?: Promise<NativeModelCatalog> };
const catalogs = new WeakMap<ApiClient, Map<string, Cache>>();

function cached(api: ApiClient, key: string) {
  let entries = catalogs.get(api); if (!entries) { entries = new Map(); catalogs.set(api, entries); }
  let entry = entries.get(key); if (!entry) { entry = {}; entries.set(key, entry); }
  return entry;
}

/** Cached choices render immediately; refreshing does not clear them or depend on callback identity. */
export function useNativeModels(api: ApiClient | undefined, projectId: string | undefined, runtime: string | undefined, connected = true, onFailure?: (error: ApiError) => void, instance?: Pick<AgentInstance, 'instance_id' | 'version'>) {
  const instanceId = instance?.instance_id;
  const key = JSON.stringify([projectId, runtime, instanceId, instance?.version]);
  const failure = useRef(onFailure); failure.current = onFailure;
  const [revision, setRevision] = useState(0);
  const [state, setState] = useState<{ api: ApiClient; key: string; value?: NativeModelCatalog; loading: boolean; error: string }>();
  const enabled = !!api && !!projectId && !!runtime && connected;
  const current = state?.api === api && state?.key === key ? state : undefined;
  const value = current ? current.value : api ? cached(api, key).value : undefined;
  const reload = useCallback(() => setRevision(value => value + 1), []);
  useEffect(() => {
    if (!api || !projectId || !runtime || !connected) return;
    let active = true; const entry = cached(api, key);
    setState({ api, key, value: entry.value, loading: true, error: '' });
    const pending = entry.pending ?? api.agentModels(projectId, runtime, instanceId);
    entry.pending = pending;
    pending.then(value => {
      entry.value = value;
      if (active) setState({ api, key, value, loading: false, error: '' });
    }).catch(error => {
      const next = asApiError(error);
      if (active) { setState({ api, key, value: entry.value, loading: false, error: next.message }); if (next.status === 401 || next.status === 403) failure.current?.(next); }
    }).finally(() => { if (entry.pending === pending) entry.pending = undefined; });
    return () => { active = false; };
  }, [api, projectId, runtime, instanceId, key, connected, revision]);
  return { value, items: value?.items ?? [], runtime: value?.runtime, loading: enabled && (!current || current.loading), error: current?.error ?? '', reload };
}

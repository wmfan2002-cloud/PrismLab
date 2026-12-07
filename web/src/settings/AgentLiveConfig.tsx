import { useEffect, useMemo, useRef, useState } from 'react';
import {
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Copy,
  Lock,
  RefreshCw,
  Search,
  Settings2,
  X,
} from 'lucide-react';
import ModelBrandIcon from '../chat/ModelBrandIcon';
import type { NativeModelChoice, NativeModelControls } from '../chat/nativeModels';
import { Button, IconButton, InlineLoading, StatusChip } from '../ui';
import { asConfigError, type AgentConfigApi, type AgentConfigError } from './api';
import { ErrorNotice } from './ErrorNotice';
import { MODEL_SOURCE } from './labels';
import type { AgentModelSourceView } from './magpieAndAccountsApi';
import type {
  AgentModelsView,
  AppliedView,
  ChannelView,
  ConfigRuntime,
  NativeChannelDrafts,
  RuntimeAuthView,
} from './types';

const PAGE_SIZE = 10;

const EFFORT_TOKENS: Record<string, string> = {
  off: 'off',
  none: 'off',
  disabled: 'off',
  false: 'off',
  minimal: 'minimal',
  min: 'minimal',
  low: 'low',
  medium: 'medium',
  mid: 'medium',
  normal: 'medium',
  high: 'high',
  xhigh: 'xhigh',
  max: 'max',
  ultra: 'ultra',
  ultrathink: 'ultrathink',
  auto: 'auto',
};

function effortTokenLabel(value: string, rawLabel?: string): string {
  const trimmed = value.trim();
  const normalized = trimmed.toLowerCase();
  if (normalized in EFFORT_TOKENS) return EFFORT_TOKENS[normalized];
  if (trimmed) return trimmed;
  return rawLabel?.trim() || 'auto';
}

const INPUT_LABELS: Record<string, string> = {
  text: '文本',
  image: '图像',
  audio: '音频',
  video: '视频',
};

function normalizeModelId(id: string | null | undefined): string {
  if (!id) return '';
  return id.trim().replace(/^(?:custom:)?prismlab\//i, '');
}

function formatTokens(value?: number): string {
  if (value === undefined || value === null) return '—';
  if (value >= 1_000_000) return `${Number((value / 1_000_000).toFixed(2))}M`;
  if (value >= 1000) return `${Number((value / 1000).toFixed(1))}K`;
  return String(value);
}

function collectFeatureBadges(item: NativeModelChoice): string[] {
  const badges: string[] = [];
  const controls = item.controls;
  if (controls?.fast_mode_supported) badges.push('Fast Mode');
  if (controls?.ultracode_supported) badges.push('Ultracode');
  for (const tier of controls?.service_tiers ?? []) {
    badges.push(tier.label || tier.value);
  }
  const inputs = (item.metadata?.inputs ?? []).filter(input => input !== 'text');
  for (const input of inputs) {
    badges.push(`${INPUT_LABELS[input] ?? input}输入`);
  }
  if (item.metadata?.tool_call === true) badges.push('工具调用');
  return [...new Set(badges)];
}

function describeRuntimeControls(controls?: NativeModelControls | null): string[] {
  if (!controls) return [];
  const items: string[] = [];
  if (controls.fast_mode_supported) items.push(`Fast Mode${controls.default_fast_mode ? '（默认开启）' : ''}`);
  if (controls.ultracode_supported) items.push(`Ultracode${controls.default_ultracode ? '（默认开启）' : ''}`);
  if (controls.service_tiers?.length) {
    items.push(`服务档位：${controls.service_tiers.map(tier => tier.label || tier.value).join(' / ')}`);
  }
  return items;
}

export type AgentLiveConfigProps = {
  api: AgentConfigApi;
  runtime: string;
  displayName: string;
  configWriter: ConfigRuntime | 'none';
  applied?: AppliedView;
  channels: ChannelView[];
  modelSource?: AgentModelSourceView | null;
  connected: boolean;
  visible?: boolean;
  onOpenQuickConfig?: () => void;
  onFailure?: (err: AgentConfigError) => void;
  refreshNonce?: number;
};

/**
 * Live configuration summary & searchable paginated model inspector.
 * Displays strictly masked credentials (`key_mask` / `auth_observed`) and truthful model metadata.
 */
export function AgentLiveConfig({
  api,
  runtime,
  displayName,
  configWriter,
  applied,
  channels,
  modelSource,
  connected,
  visible = true,
  onOpenQuickConfig,
  onFailure,
  refreshNonce = 0,
}: AgentLiveConfigProps) {
  const [localRefresh, setLocalRefresh] = useState(0);
  const [modelsState, setModelsState] = useState<{
    runtime: string;
    view: AgentModelsView | null;
    drafts: NativeChannelDrafts | null;
    auth: RuntimeAuthView | null;
    loading: boolean;
    error: string;
  }>({ runtime, view: null, drafts: null, auth: null, loading: false, error: '' });
  const [tableExpanded, setTableExpanded] = useState(true);
  const [query, setQuery] = useState('');
  const [page, setPage] = useState(1);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const failureRef = useRef(onFailure);
  failureRef.current = onFailure;
  const copyTimer = useRef<number>(0);

  useEffect(() => {
    setQuery('');
    setPage(1);
    setTableExpanded(true);
  }, [runtime]);

  useEffect(() => () => window.clearTimeout(copyTimer.current), []);

  useEffect(() => {
    if (!connected || !visible) return;
    let active = true;
    setModelsState(prev => ({
      runtime,
      view: prev.runtime === runtime ? prev.view : null,
      drafts: prev.runtime === runtime ? prev.drafts : null,
      auth: prev.runtime === runtime ? prev.auth : null,
      loading: true,
      error: '',
    }));

    const modelsPromise = api.agentModels(runtime);
    const draftsPromise = configWriter !== 'none'
      ? api.nativeChannelDrafts(configWriter).catch(() => null)
      : Promise.resolve(null);
    const authPromise = runtime === 'antigravity'
      ? api.agentAuth('antigravity').catch(() => null)
      : Promise.resolve(null);

    Promise.all([modelsPromise, draftsPromise, authPromise]).then(([view, drafts, auth]) => {
      if (!active) return;
      setModelsState({ runtime, view, drafts, auth, loading: false, error: '' });
    }).catch(err => {
      if (!active) return;
      const next = asConfigError(err);
      if (next.status === 401 || next.status === 0) failureRef.current?.(next);
      setModelsState(prev => ({
        runtime,
        view: prev.runtime === runtime ? prev.view : null,
        drafts: prev.runtime === runtime ? prev.drafts : null,
        auth: prev.runtime === runtime ? prev.auth : null,
        loading: false,
        error: next.message,
      }));
    });

    return () => { active = false; };
  }, [api, runtime, configWriter, connected, visible, refreshNonce, localRefresh]);

  const current = modelsState.runtime === runtime ? modelsState : null;
  const modelsView = current?.view ?? null;
  const draftsView = current?.drafts ?? null;
  const authView = current?.auth ?? null;
  const items = modelsView?.items ?? [];

  const managedChannel = applied?.status === 'managed' && applied.channel_id
    ? channels.find(channel => channel.id === applied.channel_id)
    : undefined;
  const primaryDraft = useMemo(() => {
    const drafts = draftsView?.drafts ?? [];
    if (!drafts.length) return undefined;
    const provider = applied?.current?.provider;
    if (provider) {
      const byProvider = drafts.find(draft => draft.provider_label === provider || draft.name === provider);
      if (byProvider) return byProvider;
    }
    const modelId = applied?.current?.model;
    if (modelId) {
      const normalized = normalizeModelId(modelId);
      const byDefaultModel = drafts.find(draft => (
        draft.default_model === modelId
        || (normalized !== '' && normalizeModelId(draft.default_model) === normalized)
      ));
      if (byDefaultModel) return byDefaultModel;
      const byListedModel = drafts.find(draft => draft.models.some(model => (
        model.id === modelId
        || (normalized !== '' && normalizeModelId(model.id) === normalized)
      )));
      if (byListedModel) return byListedModel;
    }
    const baseHost = applied?.current?.base_host;
    if (baseHost) {
      const matched = drafts.find(draft => draft.base_url.includes(baseHost));
      if (matched) return matched;
    }
    return drafts[0];
  }, [draftsView, applied?.current?.provider, applied?.current?.model, applied?.current?.base_host]);

  const isAntigravityGoogleAccount = runtime === 'antigravity' && authView?.resolved === 'google_account';
  const defaultModel = isAntigravityGoogleAccount
    ? null
    : modelsView?.default_model
      ?? applied?.current?.model
      ?? managedChannel?.default_model
      ?? primaryDraft?.default_model
      ?? null;
  const defaultThinking = isAntigravityGoogleAccount ? null : (modelsView?.default_thinking ?? null);

  const hasLocalAntigravityModels = runtime === 'antigravity' && !isAntigravityGoogleAccount && (
    authView?.resolved === 'local_api_key'
    || authView?.local_config.source === 'magpie'
    || items.some(item => item.source === 'native_config' || item.source === 'native_cache')
  );

  // Section A: Endpoint / Provider
  let providerName = '';
  let endpointDisplay = '官方 / 原生默认';
  const draftHost = primaryDraft?.base_url
    ? primaryDraft.base_url.replace(/^https?:\/\//i, '').replace(/\/.*$/, '').toLowerCase()
    : '';
  const isNonOfficialClaudeEndpoint = runtime === 'claude'
    && Boolean(draftHost)
    && draftHost !== 'api.anthropic.com';
  if (managedChannel) {
    providerName = managedChannel.provider_label;
    endpointDisplay = managedChannel.base_url;
  } else if (modelSource?.source === 'magpie') {
    providerName = modelSource.channel_name || '本机 Magpie';
    endpointDisplay = primaryDraft?.base_url || modelSource.base_url || applied?.current?.base_host || '本机 Magpie 网关';
  } else if (modelSource?.source === 'custom_api') {
    providerName = isNonOfficialClaudeEndpoint || (runtime === 'claude' && primaryDraft?.provider_label === 'Anthropic')
      ? '自定义 API'
      : (primaryDraft?.provider_label || primaryDraft?.name || '自定义 API');
    endpointDisplay = primaryDraft?.base_url || modelSource.base_url || applied?.current?.base_host || '自定义 API';
  } else if (primaryDraft?.base_url) {
    providerName = isNonOfficialClaudeEndpoint && primaryDraft.provider_label === 'Anthropic'
      ? '自定义 API'
      : (primaryDraft.provider_label || primaryDraft.name);
    endpointDisplay = primaryDraft.base_url;
  } else if (applied?.current?.base_host) {
    providerName = runtime === 'claude' && applied.current.base_host !== 'api.anthropic.com'
      ? '自定义 API'
      : (applied.current.provider ?? '');
    endpointDisplay = applied.current.base_host;
  } else if (isAntigravityGoogleAccount) {
    providerName = 'Google 官方';
    endpointDisplay = '官方 Google 账号（OAuth）';
  } else if (hasLocalAntigravityModels) {
    providerName = authView?.local_config.source === 'environment' ? '环境变量' : '本机配置';
    endpointDisplay = authView?.local_config.endpoint || '本机配置（启动时解析）';
  }

  // Section A: Masked API Key
  let keyDisplay = '未配置（使用原生登录）';
  let keyIsMask = false;
  if (managedChannel) {
    if (managedChannel.auth === 'none') {
      keyDisplay = '无认证';
    } else if (managedChannel.key_mask) {
      keyDisplay = managedChannel.key_mask;
      keyIsMask = true;
    } else {
      keyDisplay = '未配置密钥';
    }
  } else if (primaryDraft) {
    if (primaryDraft.key_mask) {
      keyDisplay = primaryDraft.key_mask;
      keyIsMask = true;
    } else if (primaryDraft.auth_observed === 'present') {
      keyDisplay = '••••••••';
      keyIsMask = true;
    } else if (primaryDraft.auth_observed === 'unknown') {
      keyDisplay = '由环境变量或命令提供（隐藏）';
    } else if (primaryDraft.auth_observed === 'absent') {
      keyDisplay = '未配置（使用原生登录）';
    } else if (primaryDraft.suggested_auth !== 'none') {
      keyDisplay = '由环境变量或命令提供（隐藏）';
    }
  } else if (runtime === 'antigravity' && authView) {
    if (authView.resolved === 'google_account') {
      keyDisplay = 'Google 账号登录（已忽略本机 API 密钥）';
    } else if (authView.local_config.key_mask) {
      keyDisplay = authView.local_config.key_mask;
      keyIsMask = true;
    } else if (authView.local_config.source === 'environment' || authView.local_config.source === 'magpie') {
      keyDisplay = '由环境变量或命令提供（隐藏）';
    }
  }

  const needle = query.trim().toLocaleLowerCase();
  const filteredItems = useMemo(() => {
    if (!needle) return items;
    return items.filter(item => `${item.id} ${item.label} ${item.detail}`.toLocaleLowerCase().includes(needle));
  }, [items, needle]);

  const totalPages = Math.max(1, Math.ceil(filteredItems.length / PAGE_SIZE));
  const safePage = Math.min(page, totalPages);
  const pageItems = filteredItems.slice((safePage - 1) * PAGE_SIZE, safePage * PAGE_SIZE);
  const hasAnyTokenSpecs = items.some(
    item => item.metadata?.context_tokens !== undefined || item.metadata?.output_tokens !== undefined,
  );
  // Columns no model fills are left out; a source shared by every model is stated once above the table instead.
  const sources = useMemo(() => [...new Set(items.map(item => item.source))], [items]);
  const showEffort = items.some(item => (item.thinking?.options?.length ?? 0) > 0);
  const showFeatures = items.some(item => collectFeatureBadges(item).length > 0);
  const showSource = sources.length > 1;
  const sharedSource = sources.length === 1 ? MODEL_SOURCE[sources[0]] ?? sources[0] : null;
  const columnCount = 1 + (hasAnyTokenSpecs ? 1 : 0) + (showEffort ? 1 : 0) + (showFeatures ? 1 : 0) + (showSource ? 1 : 0);
  const runtimeControls = describeRuntimeControls(modelsView?.controls);

  async function copyModelId(id: string) {
    try {
      await navigator.clipboard.writeText(id);
      setCopiedId(id);
      window.clearTimeout(copyTimer.current);
      copyTimer.current = window.setTimeout(() => setCopiedId(currentId => (currentId === id ? null : currentId)), 1800);
    } catch {
      // Clipboard unavailable in this context; ignore quietly.
    }
  }

  return (
    <section className="agent-live-config" aria-label={`${displayName} 当前配置`}>
      <div className="agent-live-header">
        <div className="agent-live-title">
          <h4>当前配置</h4>
          {modelsView?.notices?.length ? (
            <span className="agent-live-subtitle">{modelsView.notices[0]}</span>
          ) : null}
        </div>
        <div className="agent-live-actions">
          <IconButton
            size="sm"
            label="刷新配置"
            icon={<RefreshCw size={16} />}
            busy={!!current?.loading}
            disabled={!connected || !!current?.loading}
            onClick={() => setLocalRefresh(value => value + 1)}
          />
          {onOpenQuickConfig && (
            <Button
              size="sm"
              variant="primary"
              icon={<Settings2 size={14} />}
              disabled={!connected}
              onClick={onOpenQuickConfig}
            >
              配置接口
            </Button>
          )}
        </div>
      </div>

      {/* Section A: 4-cell hairline summary grid */}
      <div className="agent-live-grid">
        <div className="agent-live-cell">
          <span className="agent-live-label">提供方 / API 地址</span>
          <div className="agent-live-value">
            {providerName && <strong className="agent-live-provider">{providerName}</strong>}
            <code className="agent-live-code" title={endpointDisplay}>{endpointDisplay}</code>
          </div>
        </div>

        <div className="agent-live-cell">
          <span className="agent-live-label">API 密钥</span>
          <div className="agent-live-value agent-live-key">
            <Lock size={14} aria-hidden />
            {keyIsMask ? <code className="agent-live-mask">{keyDisplay}</code> : <span>{keyDisplay}</span>}
          </div>
        </div>

        <div className="agent-live-cell">
          <span className="agent-live-label">当前默认模型</span>
          <div className="agent-live-value agent-live-default">
            {defaultModel ? (
              <span className="agent-live-model-badge">
                <ModelBrandIcon model={defaultModel} size={14} />
                <code className="agent-live-code" title={defaultModel}>{defaultModel}</code>
              </span>
            ) : (
              <span>{isAntigravityGoogleAccount ? '随 Google 账号默认' : '跟随 Agent 默认'}</span>
            )}
            {defaultThinking && (
              <StatusChip tone="neutral" title={`默认思考档位：${defaultThinking}`}>
                {effortTokenLabel(defaultThinking)}
              </StatusChip>
            )}
          </div>
        </div>

        <div className="agent-live-cell">
          <span className="agent-live-label">可用模型</span>
          <div className="agent-live-value">
            {isAntigravityGoogleAccount && items.length === 0 ? (
              <span>随 Google 账号会话动态提供</span>
            ) : (
              <button
                type="button"
                className="agent-live-models-toggle"
                aria-expanded={tableExpanded}
                onClick={() => setTableExpanded(value => !value)}
              >
                <strong className="tabular-nums">{items.length} 个模型</strong>
                <ChevronDown size={14} aria-hidden />
              </button>
            )}
          </div>
        </div>
      </div>

      {runtimeControls.length > 0 && (
        <div className="agent-live-controls-bar">
          <span>运行时能力</span>
          <div className="agent-live-pill-group">
            {runtimeControls.map(item => (
              <span key={item} className="agent-live-pill">{item}</span>
            ))}
          </div>
        </div>
      )}

      {modelsView && modelsView.notices.length > 1 && (
        <div className="agent-live-notices">
          {modelsView.notices.slice(1).map((notice, index) => (
            <p key={index} className="choice-help">{notice}</p>
          ))}
        </div>
      )}

      {/* Section B: Searchable & paginated full model details table */}
      {tableExpanded && !(isAntigravityGoogleAccount && items.length === 0) && (
        <div className="agent-live-table-section">
          {current?.loading && !modelsView && (
            <InlineLoading>正在读取 {displayName} 的模型…</InlineLoading>
          )}
          {current?.error && !modelsView && (
            <ErrorNotice tone="warning" compact summary="模型列表没有载入，请刷新重试。" detail={current.error}/>
          )}
          {!current?.loading && !current?.error && items.length === 0 && (
            <p className="agent-live-empty">未读取到可用模型。</p>
          )}
          {items.length > 0 && (
            <>
              <div className="agent-live-table-toolbar">
                <label className="search-box">
                  <Search size={16} aria-hidden />
                  <input
                    type="search"
                    aria-label={`搜索 ${displayName} 模型`}
                    placeholder="搜索模型 ID 或名称"
                    value={query}
                    onChange={event => {
                      setQuery(event.target.value);
                      setPage(1);
                    }}
                  />
                  {query && (
                    <IconButton
                      size="sm"
                      label="清空模型搜索"
                      icon={<X size={16} />}
                      onClick={() => {
                        setQuery('');
                        setPage(1);
                      }}
                    />
                  )}
                </label>
                <span className="agent-live-count tabular-nums" role="status">
                  {needle ? `匹配 ${filteredItems.length} / ${items.length} 个` : `共 ${items.length} 个`}{sharedSource && ` · 均来自${sharedSource}`}
                </span>
              </div>

              {filteredItems.length === 0 ? (
                <p className="agent-live-empty">没有匹配的模型。</p>
              ) : (
                <div className="agent-live-table-wrap">
                  <table className="model-facts-table" data-cols={columnCount}>
                    <caption className="sr-only">{displayName} 全部模型详情</caption>
                    <colgroup>
                      <col className="agent-live-table-col-model" />
                      {hasAnyTokenSpecs && <col className="agent-live-table-col-context" />}
                      {showEffort && <col className="agent-live-table-col-effort" />}
                      {showFeatures && <col className="agent-live-table-col-features" />}
                      {showSource && <col className="agent-live-table-col-source" />}
                    </colgroup>
                    <thead>
                      <tr>
                        <th scope="col">模型</th>
                        {hasAnyTokenSpecs && <th scope="col">上下文 / 输出</th>}
                        {showEffort && <th scope="col" className="agent-live-table-pills">思考档位</th>}
                        {showFeatures && <th scope="col" className="agent-live-table-pills">特性 / 速度</th>}
                        {showSource && <th scope="col">来源</th>}
                      </tr>
                    </thead>
                    <tbody>
                      {pageItems.map((item, index) => {
                        const isDefault = defaultModel === item.id;
                        const hasTokens = item.metadata?.context_tokens !== undefined
                          || item.metadata?.output_tokens !== undefined;
                        const thinkingOptions = item.thinking?.options ?? [];
                        const features = collectFeatureBadges(item);
                        const sourceLabel = MODEL_SOURCE[item.source] ?? item.source;
                        const separateId = !!item.label && item.label !== item.id;
                        const copy = (
                          <IconButton
                            size="sm"
                            label={`复制模型 ID ${item.id}`}
                            title={copiedId === item.id ? '已复制' : '复制模型 ID'}
                            icon={copiedId === item.id ? <Check size={16} /> : <Copy size={16} />}
                            onClick={() => void copyModelId(item.id)}
                          />
                        );
                        return (
                          <tr key={`${item.source}:${item.id}:${index}`}>
                            <td>
                              <div className="agent-model-cell">
                                <div className="agent-model-name-row">
                                  <ModelBrandIcon model={item.id} size={14} className="agent-model-brand-icon" />
                                  <strong className="agent-model-title" title={separateId ? item.label : item.id}>
                                    {separateId ? item.label : item.id}
                                  </strong>
                                  {!separateId && isDefault && <span className="agent-model-default-badge">默认</span>}
                                  {!separateId && copy}
                                </div>
                                {separateId && (
                                  <div className="agent-live-table-id">
                                    {isDefault && <span className="agent-model-default-badge">默认</span>}
                                    <code className="agent-model-id" title={item.id}>{item.id}</code>
                                    {copy}
                                  </div>
                                )}
                              </div>
                            </td>
                            {hasAnyTokenSpecs && (
                              <td className="tabular-nums">
                                {hasTokens
                                  ? `${formatTokens(item.metadata?.context_tokens)} / ${formatTokens(item.metadata?.output_tokens)}`
                                  : '—'}
                              </td>
                            )}
                            {showEffort && (
                              <td className="agent-live-table-pills">
                                {thinkingOptions.length > 0 ? (
                                  <div className="agent-live-pill-group">
                                    {thinkingOptions.map(opt => (
                                      <span
                                        key={opt.value}
                                        className={`agent-live-pill agent-live-effort-pill${item.thinking?.current === opt.value ? ' is-active' : ''}`}
                                        title={opt.label && opt.label !== opt.value ? `${opt.value} · ${opt.label}` : opt.value}
                                      >
                                        {effortTokenLabel(opt.value, opt.label)}
                                      </span>
                                    ))}
                                  </div>
                                ) : (
                                  '—'
                                )}
                              </td>
                            )}
                            {showFeatures && (
                              <td className="agent-live-table-pills">
                                {features.length > 0 ? (
                                  <div className="agent-live-pill-group">
                                    {features.map(badge => (
                                      <span key={badge} className="agent-live-pill">{badge}</span>
                                    ))}
                                  </div>
                                ) : (
                                  '—'
                                )}
                              </td>
                            )}
                            {showSource && (
                              <td>
                                <span className="agent-model-source" title={item.detail || undefined}>
                                  {sourceLabel}
                                </span>
                              </td>
                            )}
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              )}

              {totalPages > 1 && (
                <div className="agent-live-pagination">
                  <Button
                    size="sm"
                    variant="quiet"
                    icon={<ChevronLeft size={14} />}
                    disabled={safePage <= 1}
                    onClick={() => setPage(Math.max(1, safePage - 1))}
                  >
                    上一页
                  </Button>
                  <span className="tabular-nums">第 {safePage} / {totalPages} 页</span>
                  <Button
                    size="sm"
                    variant="quiet"
                    disabled={safePage >= totalPages}
                    onClick={() => setPage(Math.min(totalPages, safePage + 1))}
                  >
                    下一页
                    <ChevronRight size={14} />
                  </Button>
                </div>
              )}
            </>
          )}
        </div>
      )}
    </section>
  );
}

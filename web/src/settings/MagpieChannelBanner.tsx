import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import {
  ArrowDownToLine,
  Check,
  ChevronDown,
  Eye,
  EyeOff,
  Lock,
  RefreshCw,
} from 'lucide-react';
import { asApiError, newId, type ApiError } from '../api';
import ModelBrandIcon from '../chat/ModelBrandIcon';
import { Button, IconButton, InlineLoading, Notice, StatusChip, publishToast } from '../ui';
import { ConfigPath } from './ConfigPath';
import { ErrorNotice } from './ErrorNotice';
import { PROTOCOL } from './labels';
import {
  MagpieAndAccountsApi,
  type MagpieDetectionView,
  type MagpieImportResult,
  type NativeChannelDraftItem,
  type NativeChannelDraftsResponse,
} from './magpieAndAccountsApi';
import { MagpieIcon, isMagpieChannel } from './MagpieIcon';
import type { ApiProtocol, ChannelModel, ChannelView } from './types';

export type MagpieChannelBannerProps = {
  token: string;
  connected: boolean;
  channels?: ChannelView[];
  onImported: (result: MagpieImportResult) => void;
  onAdoptDraft: (draft: NativeChannelDraftItem) => void;
  onFailure?: (error: ApiError) => void;
};

const PROTOCOL_OPTIONS: readonly { id: ApiProtocol; label: string }[] = [
  { id: 'anthropic-messages', label: 'Anthropic' },
  { id: 'openai-responses', label: 'OpenAI Responses' },
  { id: 'openai-chat', label: 'OpenAI Chat' },
];

const MAX_MODEL_PREVIEW = 8;
const DEFAULT_GATEWAY_URL = 'http://127.0.0.1:3425';

function isGatewayRunning(detection: MagpieDetectionView | null): boolean {
  if (!detection?.detected) return false;
  if (typeof detection.running === 'boolean') return detection.running;
  return detection.providers.length > 0;
}

function stripEndpointSuffix(url: string): string {
  return url
    .trim()
    .replace(/\/+$/, '')
    .replace(/\/v1\/chat\/completions$/i, '')
    .replace(/\/chat\/completions$/i, '')
    .replace(/\/v1$/i, '');
}

function resolveDetectedGatewayOrigin(detection: MagpieDetectionView | null): string {
  if (!detection) return DEFAULT_GATEWAY_URL;
  if (detection.gateway_url) return stripEndpointSuffix(detection.gateway_url);
  if (detection.anthropic_base_url) return stripEndpointSuffix(detection.anthropic_base_url);
  const providerUrl = detection.providers.find(provider => provider.base_url)?.base_url;
  return providerUrl ? stripEndpointSuffix(providerUrl) : DEFAULT_GATEWAY_URL;
}

function normalizeLoopbackOrigin(raw?: string | null): string | null {
  if (!raw) return null;
  const base = stripEndpointSuffix(raw);
  const match = base.match(/^https?:\/\/(127\.0\.0\.1|localhost|\[::1\]|0\.0\.0\.0|\[::\]):(\d+)$/i);
  if (!match) return null;
  return `http://127.0.0.1:${match[2]}`;
}

function normalizeUrlDedupeKey(raw: string): string {
  const loopback = normalizeLoopbackOrigin(raw);
  if (loopback) {
    const hasV1 = /\/v1(?:\/|$)/i.test(raw.trim());
    return hasV1 ? `${loopback}/v1` : loopback;
  }
  return raw.trim().replace(/\/+$/, '').toLowerCase();
}

function resolveProtocolEndpoint(
  gatewayOrigin: string,
  protocol: ApiProtocol,
  detection: MagpieDetectionView | null,
  urlEdited: boolean,
): string {
  const cleanOrigin = stripEndpointSuffix(gatewayOrigin || DEFAULT_GATEWAY_URL);
  if (protocol === 'anthropic-messages') {
    if (!urlEdited && detection?.anthropic_base_url) return detection.anthropic_base_url;
    return cleanOrigin;
  }
  if (!urlEdited && detection?.openai_base_url) return detection.openai_base_url;
  return `${cleanOrigin}/v1`;
}

function deduplicateDrafts(
  items: NativeChannelDraftItem[],
  magpieOrigins: Set<string>,
): { items: NativeChannelDraftItem[]; collapsedMagpieCount: number } {
  let collapsedMagpieCount = 0;
  const seen = new Map<string, NativeChannelDraftItem>();

  for (const draft of items) {
    const draftOrigin = normalizeLoopbackOrigin(draft.base_url);
    const pointsToMagpie = Boolean(
      (draftOrigin && magpieOrigins.has(draftOrigin))
      || (draftOrigin && (/magpie/i.test(draft.name) || /magpie/i.test(draft.provider_label))),
    );
    if (pointsToMagpie) {
      collapsedMagpieCount += 1;
      continue;
    }

    const dedupeKey = `${draft.protocol}|${normalizeUrlDedupeKey(draft.base_url)}`;
    const existing = seen.get(dedupeKey);
    if (!existing) {
      seen.set(dedupeKey, { ...draft, models: [...draft.models] });
      continue;
    }
    const existingIds = new Set(existing.models.map(model => model.id));
    for (const model of draft.models) {
      if (!existingIds.has(model.id)) {
        existingIds.add(model.id);
        existing.models.push(model);
      }
    }
    if (!existing.default_model && draft.default_model) existing.default_model = draft.default_model;
    if (!existing.key_mask && draft.key_mask) existing.key_mask = draft.key_mask;
  }

  return { items: [...seen.values()], collapsedMagpieCount };
}

/**
 * Prominent top card in Settings → 模型与服务商 → API 渠道.
 * Presents local Magpie as ONE clean, reusable gateway channel (URL + API Key + Protocol + Live Model Preview)
 * and keeps other redacted native Agent config drafts in a visually separated secondary disclosure.
 */
export function MagpieChannelBanner({
  token,
  connected,
  channels,
  onImported,
  onAdoptDraft,
  onFailure,
}: MagpieChannelBannerProps) {
  const api = useMemo(() => new MagpieAndAccountsApi(token), [token]);
  const urlInputId = useId();
  const keyInputId = useId();

  const [detection, setDetection] = useState<MagpieDetectionView | null>(null);
  const [loading, setLoading] = useState(false);
  const [detectError, setDetectError] = useState('');

  const [selectedProtocol, setSelectedProtocol] = useState<ApiProtocol>('anthropic-messages');
  const [gatewayUrlInput, setGatewayUrlInput] = useState(DEFAULT_GATEWAY_URL);
  const [urlEdited, setUrlEdited] = useState(false);
  const [apiKeyInput, setApiKeyInput] = useState('');
  const [showKey, setShowKey] = useState(false);

  const [importing, setImporting] = useState(false);
  const [importError, setImportError] = useState('');
  const [lastImported, setLastImported] = useState<MagpieImportResult | null>(null);
  const [syncedProtocols, setSyncedProtocols] = useState<ApiProtocol[]>([]);
  const [knownMagpieChannelIds, setKnownMagpieChannelIds] = useState<string[]>([]);

  const [draftsOpen, setDraftsOpen] = useState(false);
  const [draftsLoading, setDraftsLoading] = useState(false);
  const [draftsError, setDraftsError] = useState('');
  const [draftsData, setDraftsData] = useState<NativeChannelDraftsResponse | null>(null);

  const failureRef = useRef(onFailure);
  failureRef.current = onFailure;
  const urlEditedRef = useRef(urlEdited);
  urlEditedRef.current = urlEdited;
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);

  const loadDetection = useCallback((signal?: AbortSignal) => {
    if (!connected) {
      setLoading(false);
      return;
    }
    setLoading(true);
    setDetectError('');
    api.detectMagpie(signal)
      .then(view => {
        if (!mountedRef.current || signal?.aborted) return;
        setDetection(view);
        if (!urlEditedRef.current) {
          setGatewayUrlInput(resolveDetectedGatewayOrigin(view));
        }
      })
      .catch(error => {
        if (!mountedRef.current || signal?.aborted) return;
        const next = asApiError(error);
        if (next.status === 401 || next.status === 0) failureRef.current?.(next);
        if (next.status === 404 || next.status === 501) {
          setDetection({ detected: false, executable_path: null, version: null, config_path: null, providers: [], notices: [] });
        } else {
          setDetectError(next.message);
        }
      })
      .finally(() => {
        if (mountedRef.current && !signal?.aborted) setLoading(false);
      });
  }, [api, connected]);

  useEffect(() => {
    const controller = new AbortController();
    loadDetection(controller.signal);
    return () => controller.abort();
  }, [loadDetection]);

  const loadNativeDrafts = useCallback((signal?: AbortSignal) => {
    if (!connected) {
      setDraftsLoading(false);
      return;
    }
    setDraftsLoading(true);
    setDraftsError('');
    api.nativeDrafts(signal)
      .then(result => {
        if (!mountedRef.current || signal?.aborted) return;
        setDraftsData(result);
      })
      .catch(error => {
        if (!mountedRef.current || signal?.aborted) return;
        const next = asApiError(error);
        if (next.status === 401 || next.status === 0) failureRef.current?.(next);
        if (next.status === 404 || next.status === 501) {
          setDraftsData({ items: [], notices: [] });
        } else {
          setDraftsError(next.message);
        }
      })
      .finally(() => {
        if (mountedRef.current && !signal?.aborted) setDraftsLoading(false);
      });
  }, [api, connected]);

  useEffect(() => {
    if (!draftsOpen) return;
    const controller = new AbortController();
    loadNativeDrafts(controller.signal);
    return () => controller.abort();
  }, [draftsOpen, loadNativeDrafts]);

  const running = isGatewayRunning(detection);
  const onDiskOnly = Boolean(detection?.detected && !running);
  const detectedOrigin = resolveDetectedGatewayOrigin(detection);
  const trimmedGatewayOrigin = stripEndpointSuffix(gatewayUrlInput);
  const hasValidGatewayUrl = /^https?:\/\/[^\s/]+/i.test(trimmedGatewayOrigin);
  const resolvedEndpoint = trimmedGatewayOrigin
    ? resolveProtocolEndpoint(gatewayUrlInput, selectedProtocol, detection, urlEdited)
    : '';

  const liveModels = useMemo<ChannelModel[]>(() => detection?.models ?? [], [detection?.models]);
  const totalModelCount = liveModels.length > 0
    ? liveModels.length
    : (detection?.providers.reduce((sum, item) => sum + (item.model_count || 0), 0) ?? 0);

  const existingProtocolsSet = useMemo(() => {
    const set = new Set<ApiProtocol>();
    if (channels !== undefined) {
      const idSet = new Set([
        ...(detection?.existing_channel_ids ?? []),
        ...knownMagpieChannelIds,
      ]);
      for (const channel of channels) {
        if (idSet.has(channel.id) || isMagpieChannel(channel)) {
          set.add(channel.protocol);
        }
      }
      return set;
    }
    for (const proto of syncedProtocols) set.add(proto);
    if (detection?.existing_protocols) {
      for (const proto of detection.existing_protocols) set.add(proto);
    }
    return set;
  }, [detection?.existing_protocols, detection?.existing_channel_ids, channels, syncedProtocols, knownMagpieChannelIds]);

  const isSelectedProtocolExisting = existingProtocolsSet.has(selectedProtocol) || Boolean(
    channels === undefined
    && !detection?.existing_protocols
    && (detection?.existing_channel_ids?.length ?? 0) > 0,
  );

  const magpieOrigins = useMemo(() => {
    const origins = new Set<string>();
    for (const candidate of [
      detection?.gateway_url,
      detection?.anthropic_base_url,
      detection?.openai_base_url,
      ...(detection?.providers.map(provider => provider.base_url) ?? []),
      detection?.detected ? gatewayUrlInput : null,
    ]) {
      const normalized = normalizeLoopbackOrigin(candidate);
      if (normalized) origins.add(normalized);
    }
    if (detection?.detected && origins.size === 0) {
      origins.add(DEFAULT_GATEWAY_URL);
    }
    return origins;
  }, [detection, gatewayUrlInput]);

  const processedDrafts = useMemo(() => {
    if (!draftsData) return { items: [] as NativeChannelDraftItem[], collapsedMagpieCount: 0 };
    return deduplicateDrafts(draftsData.items, magpieOrigins);
  }, [draftsData, magpieOrigins]);

  const hasMagpieCollapsedNotice = Boolean(draftsData?.notices.includes('magpie_drafts_collapsed'));
  const visibleDraftNotices = useMemo(
    () => (draftsData?.notices ?? []).filter(notice => notice !== 'magpie_drafts_collapsed'),
    [draftsData?.notices],
  );
  const allDraftsPointToMagpie = Boolean(
    draftsData
    && !draftsLoading
    && !draftsError
    && processedDrafts.items.length === 0
    && (hasMagpieCollapsedNotice || processedDrafts.collapsedMagpieCount > 0),
  );

  async function handleImport() {
    if (!connected || importing || !hasValidGatewayUrl) return;
    setImporting(true);
    setImportError('');
    try {
      const trimmedUrl = gatewayUrlInput.trim();
      const trimmedKey = apiKeyInput.trim();
      const sendCustomUrl = Boolean(trimmedUrl) && (urlEdited || stripEndpointSuffix(trimmedUrl) !== detectedOrigin);
      const result = await api.importMagpie({
        command_id: newId('command'),
        protocol: selectedProtocol,
        ...(trimmedKey ? { api_key: trimmedKey } : {}),
        ...(sendCustomUrl ? { base_url: stripEndpointSuffix(trimmedUrl) } : {}),
      });
      if (!mountedRef.current) return;
      setLastImported(result);
      setSyncedProtocols(prev => (prev.includes(result.protocol) ? prev : [...prev, result.protocol]));
      const importedChannelId = result.channel?.id ?? result.channel_id;
      if (importedChannelId) {
        setKnownMagpieChannelIds(prev => (prev.includes(importedChannelId) ? prev : [...prev, importedChannelId]));
      }
      if (trimmedKey) {
        setApiKeyInput('');
        setShowKey(false);
      }
      publishToast({
        id: `magpie-imported-${result.protocol}`,
        message: result.imported
          ? `已导入本机 Magpie 渠道“${result.channel_name}”（${result.model_count} 个模型）`
          : `已同步本机 Magpie 渠道“${result.channel_name}”`,
        tone: 'success',
        durationMs: 5000,
      });
      onImported(result);
    } catch (error) {
      if (!mountedRef.current) return;
      const next = asApiError(error);
      if (next.status === 401 || next.status === 0) failureRef.current?.(next);
      setImportError(next.message);
    } finally {
      if (mountedRef.current) setImporting(false);
    }
  }

  const keyPlaceholder = detection?.caller_key_configured
    ? '检测到 Magpie 调用密钥，请填入网关 API Key'
    : '留空使用本机默认令牌（已配置调用密钥请填入）';

  const visibleDetectionNotices = (detection?.notices ?? []).filter(notice => notice !== detection?.detail);
  const canSubmitImport = connected && !importing && hasValidGatewayUrl && (running || urlEdited);
  const gatewayAuthHint = useMemo(() => {
    const raw = detection?.gateway_auth_hint?.trim();
    if (!raw) return null;
    if (raw === 'magpie-prismlab') {
      return '留空时自动使用本机默认调用令牌。';
    }
    return raw;
  }, [detection?.gateway_auth_hint]);

  return (
    <section className="magpie-banner" aria-label="本机 Magpie 与本机配置导入">
      <div className="magpie-banner-head">
        <div className="magpie-banner-title-group">
          <span className="magpie-banner-icon" aria-hidden="true">
            <MagpieIcon size={18} />
          </span>
          <div className="magpie-banner-identity">
            <div className="magpie-banner-title-row">
              <h3>本机 Magpie</h3>
              {loading && !detection ? (
                <StatusChip tone="neutral">检测中…</StatusChip>
              ) : running ? (
                <StatusChip tone="green" dot>运行中</StatusChip>
              ) : onDiskOnly ? (
                <StatusChip tone="amber">未运行</StatusChip>
              ) : (
                <StatusChip tone="neutral">未检测到</StatusChip>
              )}
              {detection?.version && (
                <span className="magpie-banner-version tabular-nums">v{detection.version.replace(/^v/i, '')}</span>
              )}
            </div>
            {running ? (
              <p className="magpie-banner-meta tabular-nums">
                <code>{detectedOrigin}</code>
                <span>·</span>
                <span>{totalModelCount} 个模型</span>
                <span>·</span>
                <span>统一网关路由，导入后可复用于任意兼容 Agent</span>
              </p>
            ) : onDiskOnly ? (
              <p className="magpie-banner-meta">已检测到本机 Magpie 配置，启动 Magpie 网关后即可一键接入。</p>
            ) : (
              <p className="magpie-banner-meta">若本机运行 Magpie 网关，可在此以单个 API 渠道形式接入其网关地址、密钥与模型列表。</p>
            )}
          </div>
        </div>
        <div className="magpie-banner-head-actions">
          <IconButton
            size="sm"
            label="刷新本机 Magpie 状态"
            icon={<RefreshCw size={14} className={loading ? 'spin' : undefined} />}
            busy={loading}
            disabled={!connected || loading}
            onClick={() => loadDetection()}
          />
        </div>
      </div>

      {(running || onDiskOnly) && (
        <div className="magpie-gateway-body">
          <div className="magpie-gateway-grid">
            <div className="magpie-gateway-field">
              <label className="magpie-gateway-label" htmlFor={urlInputId}>网关地址 (URL)</label>
              <input
                id={urlInputId}
                type="url"
                className="input magpie-gateway-input"
                aria-label="网关地址"
                value={gatewayUrlInput}
                placeholder={DEFAULT_GATEWAY_URL}
                disabled={!connected || importing}
                autoComplete="off"
                spellCheck={false}
                onChange={event => {
                  setGatewayUrlInput(event.target.value);
                  setUrlEdited(true);
                }}
              />
              <span className="magpie-gateway-endpoint-hint">
                {resolvedEndpoint
                  ? <>实际端点：<code>{resolvedEndpoint}</code></>
                  : '请填写完整的网关地址（例如 http://127.0.0.1:3425）'}
              </span>
            </div>

            <div className="magpie-gateway-field">
              <label className="magpie-gateway-label" htmlFor={keyInputId}>网关密钥 (API Key)</label>
              <div className="magpie-gateway-key-wrap">
                <Lock size={13} className="magpie-gateway-key-icon" aria-hidden="true" />
                <input
                  id={keyInputId}
                  type={showKey ? 'text' : 'password'}
                  className="input magpie-gateway-key-input"
                  aria-label="网关密钥"
                  value={apiKeyInput}
                  placeholder={keyPlaceholder}
                  disabled={!connected || importing}
                  autoComplete="off"
                  spellCheck={false}
                  onChange={event => setApiKeyInput(event.target.value)}
                />
                <button
                  type="button"
                  className="magpie-gateway-key-toggle"
                  aria-label={showKey ? '隐藏网关密钥' : '显示网关密钥'}
                  aria-pressed={showKey}
                  disabled={!connected || importing}
                  onClick={() => setShowKey(current => !current)}
                >
                  {showKey ? <EyeOff size={13} aria-hidden="true" /> : <Eye size={13} aria-hidden="true" />}
                </button>
              </div>
              {gatewayAuthHint && (
                <span className="magpie-gateway-endpoint-hint">{gatewayAuthHint}</span>
              )}
            </div>
          </div>

          {liveModels.length > 0 && (
            <div className="magpie-gateway-models">
              <div className="magpie-gateway-models-head">
                <span>可用模型</span>
                <span className="tabular-nums">{liveModels.length}</span>
              </div>
              <ul className="magpie-gateway-model-strip" aria-label="Magpie 可用模型预览">
                {liveModels.slice(0, MAX_MODEL_PREVIEW).map(model => (
                  <li key={model.id} className="magpie-gateway-model-chip" title={model.id}>
                    <ModelBrandIcon model={model.id} size={12} />
                    <span>{model.label || model.id}</span>
                  </li>
                ))}
                {liveModels.length > MAX_MODEL_PREVIEW && (
                  <li className="magpie-gateway-model-more tabular-nums">+{liveModels.length - MAX_MODEL_PREVIEW}</li>
                )}
              </ul>
            </div>
          )}

          <div className="magpie-gateway-controls">
            <div className="magpie-gateway-protocol-row">
              <span className="magpie-gateway-protocol-label">接口协议</span>
              <div className="segmented magpie-protocol-segmented" role="group" aria-label="Magpie 接口协议">
                {PROTOCOL_OPTIONS.map(option => {
                  const synced = existingProtocolsSet.has(option.id);
                  return (
                    <button
                      key={option.id}
                      type="button"
                      aria-pressed={selectedProtocol === option.id}
                      disabled={!connected || importing}
                      onClick={() => setSelectedProtocol(option.id)}
                    >
                      <span>{option.label}</span>
                      {synced && <span className="magpie-protocol-synced-dot" title="已导入该协议渠道" aria-hidden="true" />}
                    </button>
                  );
                })}
              </div>
            </div>

            <Button
              size="sm"
              variant="primary"
              busy={importing}
              disabled={!canSubmitImport}
              onClick={() => void handleImport()}
            >
              {isSelectedProtocolExisting ? '同步 Magpie 渠道' : '导入为 Magpie 渠道'}
            </Button>
          </div>
        </div>
      )}

      {onDiskOnly && detection?.config_path && (
        <div className="magpie-banner-path">
          <span>配置文件</span>
          <ConfigPath path={detection.config_path} />
        </div>
      )}

      {visibleDetectionNotices.length > 0 && (
        <div className="magpie-banner-notices">
          {visibleDetectionNotices.map((notice, index) => (
            <p key={index} className="choice-help">{notice}</p>
          ))}
        </div>
      )}

      {detectError && (
        <ErrorNotice tone="warning" compact summary="未能读取本机 Magpie 状态。" detail={detectError} />
      )}
      {importError && (
        <ErrorNotice tone="error" compact role="alert" summary="导入本机 Magpie 渠道失败，请重试。" detail={importError} />
      )}
      {lastImported && (
        <Notice tone="success" compact role="status">
          <span className="magpie-import-receipt">
            <Check size={14} aria-hidden="true" />
            <span>
              {lastImported.imported ? '已导入' : '已同步'} <strong>{lastImported.channel_name}</strong>（{PROTOCOL[lastImported.protocol]} · {lastImported.model_count} 个模型）
            </span>
          </span>
        </Notice>
      )}

      <div className="magpie-secondary-import">
        <button
          type="button"
          className="magpie-secondary-import-toggle"
          disabled={!connected}
          aria-expanded={draftsOpen}
          onClick={() => setDraftsOpen(open => !open)}
        >
          <ArrowDownToLine size={13} aria-hidden="true" />
          <span>从其他本机配置导入</span>
          <ChevronDown size={13} aria-hidden="true" className={draftsOpen ? 'magpie-chevron is-open' : 'magpie-chevron'} />
        </button>

        {draftsOpen && (
          <div className="magpie-native-drafts" aria-label="从其他本机配置导入">
            <div className="magpie-native-drafts-head">
              <div>
                <h4>其他本机 Agent 配置草稿</h4>
                <p>仅扫描指向非 Magpie 端点的自定义 API 配置并自动去重，密钥仍需在表单中确认。</p>
              </div>
              <IconButton
                size="sm"
                label="重新扫描本机配置草稿"
                icon={<RefreshCw size={14} className={draftsLoading ? 'spin' : undefined} />}
                busy={draftsLoading}
                disabled={!connected || draftsLoading}
                onClick={() => loadNativeDrafts()}
              />
            </div>

            {draftsLoading && !draftsData && <InlineLoading>正在读取本机 Agent 配置…</InlineLoading>}
            {draftsError && (
              <ErrorNotice tone="warning" compact summary="未能读取本机 Agent 配置草稿。" detail={draftsError} />
            )}

            {allDraftsPointToMagpie && (
              <p className="magpie-draft-collapsed-hint" role="status">
                检测到本机 Agent 配置均指向本机 Magpie 网关，直接使用上方一键接入即可。
              </p>
            )}

            {!allDraftsPointToMagpie && processedDrafts.items.length > 0 && (
              <>
                {(hasMagpieCollapsedNotice || processedDrafts.collapsedMagpieCount > 0) && (
                  <p className="choice-help">已自动过滤指向本机 Magpie 网关的重复配置，以下为其他独立 API 端点。</p>
                )}
                <ul className="magpie-draft-list" aria-label="可导入的本机渠道草稿">
                  {processedDrafts.items.map(draft => (
                    <li key={draft.source_id} className="magpie-draft-item">
                      <div className="magpie-draft-info">
                        <div className="magpie-draft-name-row">
                          <strong>{draft.name}</strong>
                          <span className="magpie-draft-meta tabular-nums">
                            {PROTOCOL[draft.protocol]} · {draft.models.length} 个模型
                          </span>
                        </div>
                        <code className="magpie-draft-url">{draft.base_url}</code>
                        <div className="magpie-draft-sub">
                          {draft.default_model && <span>默认模型：<code>{draft.default_model}</code></span>}
                          {draft.key_mask && (
                            <span className="magpie-draft-mask">
                              <Lock size={12} aria-hidden="true" />
                              <code>{draft.key_mask}</code>
                            </span>
                          )}
                        </div>
                      </div>
                      <Button
                        size="sm"
                        variant="secondary"
                        disabled={!connected}
                        onClick={() => onAdoptDraft(draft)}
                      >
                        填入新建渠道
                      </Button>
                    </li>
                  ))}
                </ul>
              </>
            )}

            {!allDraftsPointToMagpie && draftsData && !draftsLoading && processedDrafts.items.length === 0 && !draftsError && (
              <p className="choice-help">未在其他本机 Agent 配置中发现可导入的自定义 API 渠道。</p>
            )}

            {visibleDraftNotices.map((notice, index) => (
              <p key={index} className="choice-help">{notice}</p>
            ))}
          </div>
        )}
      </div>
    </section>
  );
}

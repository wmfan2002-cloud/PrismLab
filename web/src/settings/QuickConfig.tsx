import { useEffect, useMemo, useRef, useState } from 'react';
import { Check, Eye, EyeOff, Globe, Plus, Search, ShieldCheck, Star, X } from 'lucide-react';
import { newId } from '../api';
import { composingKey } from '../chat/ComposerSelectors';
import { Button, Field, IconButton, ModalFooter, Notice, StatusChip } from '../ui';
import type { AgentConfigApi, AgentConfigError } from './api';
import { endpointProblem } from './ChannelForm';
import { ModelCapabilityBadges } from './ChannelModelList';
import { CHANNEL_MODEL_LIMIT, channelModelIdProblem, channelModelsProblem, channelTextBytesProblem, mergeImportedModels } from './channelModels';
import { CheckDialog } from './CheckDialog';
import { AUTH, PROTOCOL, defaultAuth, defaultProtocol, incompatibility } from './labels';
import { NativeWriteDialog, ReleaseDialog } from './NativeWrite';
import type {
  ApiAuth,
  ApiProtocol,
  AppliedView,
  ChannelModel,
  ChannelView,
  ChannelWrite,
  ChannelWriteReceipt,
  ConfigRuntime,
  Preset,
  SecretUpdate,
} from './types';
import { useWrite } from './useWrite';
import { WriteStatus } from './WriteStatus';

const LOOPBACK = /^http:\/\/(localhost|127(?:\.\d{1,3}){3}|\[::1\])(?::\d+)?(?:\/|$)/i;
const MAX_VISIBLE_CHIPS = 60;

function cleanText(value: string) {
  return !!value && value.trim() === value && !/[\u0000-\u001f\u007f]/.test(value);
}

export type QuickConfigProps = {
  api: AgentConfigApi;
  runtime: ConfigRuntime;
  agentName: string;
  applied?: AppliedView;
  channels: ChannelView[];
  presets: Preset[];
  connected: boolean;
  /** When rendered inside `<Modal>`, omits the outer card chrome/header and uses `<ModalFooter>`. */
  inModal?: boolean;
  onLockChange?: (locked: boolean) => void;
  onClose: () => void;
  onChannelSaved: (receipt: ChannelWriteReceipt) => void;
  onApplied: () => void;
  onFailure?: (err: AgentConfigError) => void;
};

/**
 * 3-step API endpoint, key & model configuration flow:
 * 1) Endpoint + write-only API Key + Protocol
 * 2) Save & fetch models (via CheckDialog with network confirmation) + select/add models & default model
 * 3) Diff preview & apply to the Agent's native config (via NativeWriteDialog)
 */
export function QuickConfig({
  api,
  runtime,
  agentName,
  applied,
  channels,
  presets,
  connected,
  inModal = false,
  onLockChange,
  onClose,
  onChannelSaved,
  onApplied,
  onFailure,
}: QuickConfigProps) {
  const existingManaged = applied?.status === 'managed' && applied.channel_id
    ? channels.find(item => item.id === applied.channel_id)
    : undefined;

  const [channelId] = useState(() => existingManaged?.id ?? newId('channel'));
  const [savedChannel, setSavedChannel] = useState<ChannelView | null>(existingManaged ?? null);
  const [presetId, setPresetId] = useState(existingManaged?.preset_id ?? '');
  const [name, setName] = useState(existingManaged?.name ?? `${agentName} 渠道`);
  const [providerLabel, setProviderLabel] = useState(existingManaged?.provider_label ?? agentName);
  const [baseUrl, setBaseUrl] = useState(existingManaged?.base_url ?? '');
  const [protocol, setProtocol] = useState<ApiProtocol>(existingManaged?.protocol ?? defaultProtocol(runtime));
  const [auth, setAuth] = useState<ApiAuth>(existingManaged?.auth ?? defaultAuth(runtime));
  const [loopback, setLoopback] = useState(() => LOOPBACK.test(existingManaged?.base_url ?? ''));
  const [key, setKey] = useState('');
  const [showKey, setShowKey] = useState(false);
  const [models, setModels] = useState<ChannelModel[]>(() => existingManaged?.models ?? []);
  const [defaultModel, setDefaultModel] = useState<string | null>(existingManaged?.default_model ?? null);

  const [modelQuery, setModelQuery] = useState('');
  const [manualModel, setManualModel] = useState('');
  const [issue, setIssue] = useState<string | null>(null);
  const [statusNote, setStatusNote] = useState<string>('');
  const [dirtySinceSave, setDirtySinceSave] = useState(!existingManaged);
  const [draftKeyHint, setDraftKeyHint] = useState<string | undefined>(undefined);
  const [checkChannel, setCheckChannel] = useState<ChannelView | null>(null);
  const [applyTarget, setApplyTarget] = useState<{ channel: ChannelView; model?: string } | null>(null);
  const [releaseOpen, setReleaseOpen] = useState(false);
  const [nativeWriteBusy, setNativeWriteBusy] = useState(false);
  const [loadingLatest, setLoadingLatest] = useState(false);
  const [appliedFinished, setAppliedFinished] = useState(false);

  const composing = useRef(false);
  const userTouched = useRef(false);
  const mountedRef = useRef(true);
  const write = useWrite(api, onFailure);
  const totalLocked = write.locked || nativeWriteBusy;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    onLockChange?.(totalLocked);
  }, [totalLocked, onLockChange]);
  useEffect(() => () => {
    onLockChange?.(false);
  }, [onLockChange]);

  // Pre-fill public fields from native config when no managed channel is active yet.
  useEffect(() => {
    if (existingManaged || !connected) return;
    let active = true;
    api.nativeChannelDrafts(runtime).then(result => {
      if (!active || userTouched.current || !result.drafts.length) return;
      const currentProvider = applied?.current?.provider;
      const rawModel = applied?.current?.model;
      const normalizedModel = rawModel?.replace(/^(?:custom:)?prismlab\//, '');
      const currentHost = applied?.current?.base_host;
      const draft =
        (currentProvider && result.drafts.find(item => item.provider_label === currentProvider || item.name === currentProvider))
        || (rawModel && result.drafts.find(item =>
          item.default_model === rawModel
          || (normalizedModel && item.default_model === normalizedModel)
          || item.models.some(m => m.id === rawModel || (normalizedModel && m.id === normalizedModel)),
        ))
        || (currentHost && result.drafts.find(item => item.base_url.includes(currentHost)))
        || result.drafts[0];
      setProviderLabel(draft.provider_label || agentName);
      setName(draft.name || `${agentName} 渠道`);
      setBaseUrl(draft.base_url);
      setLoopback(false);
      setProtocol(draft.protocol);
      setAuth(draft.suggested_auth);
      if (draft.models.length) setModels(draft.models);
      if (draft.default_model) setDefaultModel(draft.default_model);
      if (draft.key_mask) setDraftKeyHint(`本机已配置 ${draft.key_mask}，写入工作台渠道需重新粘贴密钥`);
      else if (draft.auth_observed === 'unknown') setDraftKeyHint('密钥由环境变量或命令提供，新渠道请另填密钥');
    }).catch(() => undefined);
    return () => { active = false; };
  }, [api, runtime, agentName, existingManaged, connected, applied?.current?.provider, applied?.current?.model, applied?.current?.base_host]);

  const hasSavedKey = !!savedChannel?.key_mask;
  const trimmedUrl = baseUrl.trim();
  const isHttp = trimmedUrl.startsWith('http://');
  const protocolCompat = incompatibility(runtime, {
    protocol,
    auth,
    default_model: 'placeholder',
    key_mask: 'saved',
    header_masks: savedChannel?.header_masks,
  });

  function markDirty() {
    userTouched.current = true;
    setDirtySinceSave(true);
    setIssue(null);
  }

  function handleUrlChange(next: string) {
    markDirty();
    setBaseUrl(next);
    const trimmed = next.trim();
    if (!trimmed.startsWith('http://')) {
      setLoopback(false);
    }
  }

  function applyPreset(preset: Preset | null) {
    markDirty();
    if (!preset) {
      setPresetId('');
      return;
    }
    const previous = presets.find(item => item.id === presetId);
    setPresetId(preset.id);
    setProviderLabel(preset.name);
    setBaseUrl(preset.base_url);
    if (!preset.base_url.trim().startsWith('http://')) {
      setLoopback(false);
    }
    setProtocol(preset.protocol);
    setAuth(preset.auth);
    if (!name || name === `${agentName} 渠道` || name === previous?.name) {
      setName(preset.name);
    }
  }

  function chooseProtocol(next: ApiProtocol) {
    markDirty();
    const expectedDefault = (value: ApiProtocol): ApiAuth => (value === 'anthropic-messages' ? 'x-api-key' : 'bearer');
    setProtocol(next);
    if (auth === expectedDefault(protocol)) {
      setAuth(expectedDefault(next));
    }
  }

  function addManualModel() {
    const id = manualModel.trim();
    if (!id || write.locked) return;
    const problem = channelModelIdProblem(id);
    if (problem) {
      setIssue(problem);
      return;
    }
    if (key && id.includes(key)) {
      setIssue('密钥不能出现在模型编号中。');
      return;
    }
    if (models.some(item => item.id === id)) {
      markDirty();
      setDefaultModel(id);
      setManualModel('');
      setStatusNote(`已将现有模型 ${id} 设为默认模型。`);
      return;
    }
    const nextModels: ChannelModel[] = [...models, { id, label: null, origin: 'manual', observed_at: null }];
    const limitProblem = channelModelsProblem(nextModels, defaultModel ?? id);
    if (limitProblem) {
      setIssue(limitProblem);
      return;
    }
    markDirty();
    setModels(nextModels);
    setDefaultModel(id);
    setManualModel('');
    setStatusNote(`已添加模型 ${id} 并设为默认。`);
  }

  function removeModel(id: string) {
    markDirty();
    const next = models.filter(item => item.id !== id);
    setModels(next);
    if (defaultModel === id) {
      setDefaultModel(next[0]?.id ?? null);
    }
  }

  function buildChannelBody(nextModels: ChannelModel[], nextDefault: string | null): ChannelWrite | null {
    const cleanName = name.trim() || `${agentName} 渠道`;
    const cleanProvider = providerLabel.trim() || cleanName;
    if (!cleanText(cleanName)) {
      setIssue('渠道名称不能包含首尾空格或控制字符。');
      return null;
    }
    const nameBytes = channelTextBytesProblem(cleanName, '渠道名称');
    if (nameBytes) {
      setIssue(nameBytes);
      return null;
    }
    if (!cleanText(cleanProvider)) {
      setIssue('提供方名称不能包含首尾空格或控制字符。');
      return null;
    }
    const providerBytes = channelTextBytesProblem(cleanProvider, '提供方名称');
    if (providerBytes) {
      setIssue(providerBytes);
      return null;
    }
    const urlIssue = endpointProblem(trimmedUrl, loopback);
    if (urlIssue) {
      setIssue(urlIssue);
      return null;
    }
    if (auth !== 'none') {
      if (!key && !hasSavedKey) {
        setIssue('此认证方式需要填写 API 密钥。');
        return null;
      }
      if (key && !cleanText(key)) {
        setIssue('密钥首尾不能有空格、换行或控制字符。');
        return null;
      }
    }
    if (key && (trimmedUrl.includes(key) || nextModels.some(item => item.id.includes(key)))) {
      setIssue('密钥不能出现在端点或模型编号中。');
      return null;
    }
    const modelsProblem = channelModelsProblem(nextModels, nextDefault);
    if (modelsProblem) {
      setIssue(modelsProblem);
      return null;
    }
    const keyPayload: SecretUpdate = auth === 'none'
      ? (hasSavedKey ? { op: 'clear' } : { op: 'keep' })
      : key
        ? { op: 'set', value: key }
        : { op: 'keep' };

    return {
      command_id: newId('command'),
      expected_version: savedChannel?.version ?? '0',
      name: cleanName,
      preset_id: presetId || null,
      provider_label: cleanProvider,
      protocol,
      base_url: trimmedUrl,
      auth,
      key: keyPayload,
      models: nextModels,
      default_model: nextDefault,
      allow_loopback_http: isHttp && loopback,
      http_proxy: savedChannel ? { op: 'keep' } : { op: 'clear' },
    };
  }

  function saveAndFetchModels() {
    if (!connected || write.locked) return;
    setIssue(null);
    setStatusNote('');
    const body = buildChannelBody(models, defaultModel);
    if (!body) return;
    write.run(
      body.command_id,
      client => client.putChannel(channelId, body),
      operation => (operation.kind === 'channel_write' && operation.receipt.command_id === body.command_id ? operation.receipt : null),
      receipt => {
        setKey('');
        setShowKey(false);
        setSavedChannel(receipt.channel);
        setDirtySinceSave(false);
        onChannelSaved(receipt);
        setCheckChannel(receipt.channel);
      },
    );
  }

  async function reloadLatestChannel() {
    if (!connected || loadingLatest) return;
    setLoadingLatest(true);
    setIssue(null);
    try {
      const result = await api.channels();
      if (!mountedRef.current) return;
      const latest = result.items.find(item => item.id === channelId);
      if (!latest) {
        setIssue('此渠道已在别处删除，无法继续保存。');
        return;
      }
      setSavedChannel(latest);
      setPresetId(latest.preset_id ?? '');
      setName(latest.name);
      setProviderLabel(latest.provider_label);
      setBaseUrl(latest.base_url);
      setProtocol(latest.protocol);
      setAuth(latest.auth);
      setLoopback(LOOPBACK.test(latest.base_url));
      setModels(latest.models);
      setDefaultModel(latest.default_model);
      setKey('');
      setDirtySinceSave(false);
      write.clear();
      setStatusNote(`已载入最新保存版本 v${latest.version}，可继续核对并应用。`);
    } catch {
      if (mountedRef.current) setIssue('暂时无法读取最新渠道版本，请稍后再试。');
    } finally {
      if (mountedRef.current) setLoadingLatest(false);
    }
  }

  function previewAndApply() {
    if (!connected || totalLocked || !applied) return;
    setIssue(null);
    setStatusNote('');

    const typed = manualModel.trim();
    let nextModels = models;
    let nextDefault = defaultModel;
    if (typed) {
      const idIssue = channelModelIdProblem(typed);
      if (idIssue) {
        setIssue(idIssue);
        return;
      }
      if (key && typed.includes(key)) {
        setIssue('密钥不能出现在模型编号中。');
        return;
      }
      if (!nextModels.some(item => item.id === typed)) {
        nextModels = [...nextModels, { id: typed, label: null, origin: 'manual', observed_at: null }];
      }
      if (!nextDefault) nextDefault = typed;
    }

    if (!nextDefault && nextModels.length) {
      nextDefault = nextModels[0].id;
    }

    const compat = incompatibility(runtime, {
      protocol,
      auth,
      default_model: nextDefault,
      key_mask: key ? 'pending' : savedChannel?.key_mask ?? null,
      header_masks: savedChannel?.header_masks,
    });
    if (compat) {
      setIssue(compat);
      return;
    }

    const defaultChanged = (savedChannel?.default_model ?? null) !== (nextDefault ?? null);
    if (savedChannel && !dirtySinceSave && !key && !typed && !defaultChanged) {
      setApplyTarget({ channel: savedChannel, model: savedChannel.default_model ?? undefined });
      return;
    }

    const body = buildChannelBody(nextModels, nextDefault);
    if (!body) return;

    if (typed) {
      setModels(nextModels);
      setManualModel('');
    }
    if (nextDefault !== defaultModel) {
      setDefaultModel(nextDefault);
    }

    write.run(
      body.command_id,
      client => client.putChannel(channelId, body),
      operation => (operation.kind === 'channel_write' && operation.receipt.command_id === body.command_id ? operation.receipt : null),
      receipt => {
        setKey('');
        setShowKey(false);
        setSavedChannel(receipt.channel);
        setDirtySinceSave(false);
        onChannelSaved(receipt);
        setApplyTarget({ channel: receipt.channel, model: receipt.channel.default_model ?? undefined });
      },
    );
  }

  const needle = modelQuery.trim().toLocaleLowerCase();
  const filteredModels = useMemo(() => {
    if (!needle) return models;
    return models.filter(item => `${item.id} ${item.label ?? ''}`.toLocaleLowerCase().includes(needle));
  }, [models, needle]);
  const visibleModels = filteredModels.slice(0, MAX_VISIBLE_CHIPS);
  const hiddenModelCount = Math.max(0, filteredModels.length - visibleModels.length);

  const stepsContent = (
    <>
      {/* Step 1: Endpoint + Key + Protocol */}
      <fieldset className="quick-config-step" disabled={write.locked}>
        <legend className="quick-config-step-title">
          <span className="quick-config-step-num">1</span>
          <span>接口与密钥</span>
        </legend>

        {presets.length > 0 && (
          <div className="quick-config-presets" role="group" aria-label="快捷提供方预设">
            {presets.map(preset => (
              <button
                key={preset.id}
                type="button"
                aria-pressed={presetId === preset.id}
                onClick={() => applyPreset(preset)}
              >
                <span>{preset.name}</span>
                {presetId === preset.id && <Check size={12} aria-hidden />}
              </button>
            ))}
            <button
              type="button"
              aria-pressed={!presetId}
              onClick={() => applyPreset(null)}
            >
              <span>自定义</span>
              {!presetId && <Check size={12} aria-hidden />}
            </button>
          </div>
        )}

        <div className="quick-config-fields">
          <Field label="接口地址">
            <input
              value={baseUrl}
              inputMode="url"
              spellCheck={false}
              autoComplete="off"
              placeholder="https://api.example.com/v1"
              onChange={event => handleUrlChange(event.target.value)}
            />
          </Field>

          {auth === 'none' ? null : (
            <Field label="API 密钥" hint={hasSavedKey ? `已保存 ${savedChannel?.key_mask}` : draftKeyHint}>
              <div className="quick-config-key-wrap">
                <input
                  type={showKey ? 'text' : 'password'}
                  value={key}
                  autoComplete="new-password"
                  spellCheck={false}
                  autoCapitalize="off"
                  placeholder={hasSavedKey ? '留空保留现有密钥' : '粘贴 API 密钥'}
                  onChange={event => {
                    markDirty();
                    setKey(event.target.value);
                  }}
                />
                <IconButton
                  size="sm"
                  label={showKey ? '隐藏密钥' : '显示密钥'}
                  icon={showKey ? <EyeOff size={16} /> : <Eye size={16} />}
                  onClick={() => setShowKey(value => !value)}
                />
              </div>
            </Field>
          )}
        </div>

        {isHttp && (
          <label className="profile-check">
            <input
              type="checkbox"
              checked={loopback}
              onChange={event => {
                markDirty();
                setLoopback(event.target.checked);
              }}
            />
            <span>允许本机回环 HTTP（不加密）</span>
          </label>
        )}

        <div className="quick-config-fields quick-config-protocol-row">
          <Field label="协议类型">
            <select value={protocol} onChange={event => chooseProtocol(event.target.value as ApiProtocol)}>
              {Object.entries(PROTOCOL).map(([value, label]) => (
                <option key={value} value={value}>{label}</option>
              ))}
            </select>
          </Field>
          <Field label="认证方式">
            <select
              value={auth}
              onChange={event => {
                markDirty();
                setAuth(event.target.value as ApiAuth);
              }}
            >
              {Object.entries(AUTH).map(([value, label]) => (
                <option key={value} value={value}>{label}</option>
              ))}
            </select>
          </Field>
          <Field label="渠道名称">
            <input
              value={name}
              maxLength={160}
              autoComplete="off"
              placeholder={`${agentName} 渠道`}
              onChange={event => {
                markDirty();
                setName(event.target.value);
              }}
            />
          </Field>
        </div>

        {protocolCompat && (
          <Notice tone="warning" compact>{protocolCompat}</Notice>
        )}
      </fieldset>

      {/* Step 2: Fetch & pick models */}
      <fieldset className="quick-config-step" disabled={write.locked}>
        <legend className="quick-config-step-title">
          <span className="quick-config-step-num">2</span>
          <span>获取与选择模型</span>
        </legend>

        <div className="quick-config-step-actions">
          <Button
            size="sm"
            variant="secondary"
            icon={<Globe size={14} />}
            busy={write.busy}
            disabled={!connected || write.locked}
            onClick={saveAndFetchModels}
          >
            保存并获取模型
          </Button>
          {models.length > 0 && (
            <StatusChip tone="neutral">已选 {models.length} 个模型</StatusChip>
          )}
        </div>

        <div className="quick-config-manual-row">
          <Field label="手动添加模型 ID">
            <input
              value={manualModel}
              spellCheck={false}
              autoComplete="off"
              placeholder="输入模型 ID，按 Enter 添加"
              onChange={event => {
                setManualModel(event.target.value);
                setIssue(null);
              }}
              onKeyDown={event => {
                if (composingKey(event, composing.current)) return;
                if (event.key === 'Enter') {
                  event.preventDefault();
                  event.stopPropagation();
                  addManualModel();
                }
              }}
            />
          </Field>
          <Button size="sm" icon={<Plus size={14} />} disabled={!manualModel.trim() || write.locked} onClick={addManualModel}>
            添加
          </Button>
        </div>

        {models.length > 6 && (
          <label className="search-box quick-config-model-search">
            <Search size={14} aria-hidden />
            <input
              type="search"
              aria-label="筛选候选模型"
              placeholder={`筛选已获取的 ${models.length} 个模型…`}
              value={modelQuery}
              onChange={event => setModelQuery(event.target.value)}
            />
            {modelQuery && (
              <IconButton size="sm" label="清空模型筛选" icon={<X size={16} />} onClick={() => setModelQuery('')} />
            )}
          </label>
        )}

        {visibleModels.length > 0 && (
          <div className="quick-config-model-chips" role="group" aria-label="选择默认模型">
            {visibleModels.map(item => {
              const isSelected = defaultModel === item.id;
              return (
                <div key={item.id} className={`quick-config-chip${isSelected ? ' is-selected' : ''}`}>
                  <button
                    type="button"
                    aria-pressed={isSelected}
                    onClick={() => {
                      markDirty();
                      setDefaultModel(item.id);
                    }}
                  >
                    {isSelected && <Star size={12} aria-hidden />}
                    <span className="mono">{item.label && item.label !== item.id ? `${item.label} (${item.id})` : item.id}</span>
                    <ModelCapabilityBadges model={item} />
                  </button>
                  <button
                    type="button"
                    className="quick-config-chip-remove"
                    aria-label={`移除模型 ${item.id}`}
                    onClick={() => removeModel(item.id)}
                  >
                    <X size={12} aria-hidden />
                  </button>
                </div>
              );
            })}
          </div>
        )}
        {hiddenModelCount > 0 && (
          <p className="choice-help">还有 {hiddenModelCount} 个模型未展开。</p>
        )}

        {models.length > 0 && (
          <Field label="默认模型" className="quick-config-default-select">
            <select
              value={defaultModel ?? ''}
              onChange={event => {
                markDirty();
                setDefaultModel(event.target.value || null);
              }}
            >
              <option value="">请选择默认模型</option>
              {models.map(item => (
                <option key={item.id} value={item.id}>
                  {item.label && item.label !== item.id ? `${item.label} (${item.id})` : item.id}
                </option>
              ))}
            </select>
          </Field>
        )}
      </fieldset>

      {statusNote && <Notice tone="info" compact role="status">{statusNote}</Notice>}
      {issue && <Notice tone="error" compact role="alert">{issue}</Notice>}
      <WriteStatus
        write={write}
        summary={write.error?.code === 'version_conflict' || write.error?.code === 'busy' ? undefined : '保存失败，请重试。'}
        hint={write.error?.code === 'version_conflict' ? (
          <Button
            size="sm"
            className="settings-inline-actions"
            busy={loadingLatest}
            disabled={!connected || loadingLatest}
            onClick={() => void reloadLatestChannel()}
          >
            刷新最新渠道
          </Button>
        ) : undefined}
      />
    </>
  );

  const footerActions = (
    <>
      <Button variant="secondary" disabled={totalLocked} onClick={onClose}>取消</Button>
      <Button
        variant="primary"
        icon={<ShieldCheck size={14} />}
        busy={write.busy}
        disabled={!connected || totalLocked || !applied || applied.pending_write}
        onClick={previewAndApply}
      >
        预览并应用
      </Button>
    </>
  );

  const dialogs = (
    <>
      {checkChannel && (
        <CheckDialog
          api={api}
          channel={checkChannel}
          writers={[runtime]}
          connected={connected}
          initialKind="models"
          autoPreview
          onClose={() => setCheckChannel(null)}
          onFailure={onFailure}
          onImportModels={imported => {
            const merged = mergeImportedModels(models, imported, CHANNEL_MODEL_LIMIT);
            markDirty();
            setModels(merged.models);
            setDefaultModel(prev => prev ?? merged.models[0]?.id ?? null);
            setCheckChannel(null);
            if (merged.skippedCapCount > 0) {
              setStatusNote(`已新增 ${merged.addedCount} 个模型（已达 ${CHANNEL_MODEL_LIMIT} 个上限，忽略 ${merged.skippedCapCount} 个）。`);
            } else if (merged.addedCount > 0) {
              setStatusNote(`已新增 ${merged.addedCount} 个模型${merged.updatedCount > 0 ? `，同步 ${merged.updatedCount} 个已有模型信息` : ''}。`);
            } else {
              setStatusNote(`所获取模型均已在列表中，已同步 ${merged.updatedCount} 个模型信息。`);
            }
          }}
        />
      )}

      {applyTarget && applied && (
        <NativeWriteDialog
          api={api}
          runtime={runtime}
          agentName={agentName}
          applied={applied}
          action={{ kind: 'apply', channel: applyTarget.channel, model: applyTarget.model }}
          connected={connected}
          onBusyChange={setNativeWriteBusy}
          onClose={() => {
            setApplyTarget(null);
            if (appliedFinished) {
              setAppliedFinished(false);
              onClose();
            }
          }}
          onDone={() => {
            setAppliedFinished(true);
            onApplied();
          }}
          onReloaded={onApplied}
          onRelease={() => {
            setApplyTarget(null);
            setAppliedFinished(false);
            setReleaseOpen(true);
          }}
          onFailure={onFailure}
        />
      )}

      {releaseOpen && applied && (
        <ReleaseDialog
          api={api}
          runtime={runtime}
          agentName={agentName}
          applied={applied}
          connected={connected}
          onBusyChange={setNativeWriteBusy}
          onClose={() => setReleaseOpen(false)}
          onDone={() => {
            setReleaseOpen(false);
            onApplied();
            onClose();
          }}
          onFailure={onFailure}
        />
      )}
    </>
  );

  if (inModal) {
    return (
      <>
        <div
          className="modal-body quick-config-modal-body"
          onCompositionStart={() => { composing.current = true; }}
          onCompositionEnd={() => { composing.current = false; }}
          onKeyDown={event => { composingKey(event, composing.current); }}
        >
          {stepsContent}
        </div>
        <ModalFooter context={`确认后写入 ${agentName} 的本机配置，之后可恢复。`}>
          {footerActions}
        </ModalFooter>
        {dialogs}
      </>
    );
  }

  return (
    <section
      className="quick-config-panel"
      aria-label={`快捷配置 ${agentName}`}
      onCompositionStart={() => { composing.current = true; }}
      onCompositionEnd={() => { composing.current = false; }}
      onKeyDown={event => { composingKey(event, composing.current); }}
    >
      <header className="quick-config-header">
        <div>
          <h4>配置 {agentName} 接口与模型</h4>
          <p>应用后写入 {agentName} 的本机配置，可随时恢复。</p>
        </div>
        <IconButton size="sm" label="收起快捷配置" icon={<X size={16} />} disabled={write.locked} onClick={onClose} />
      </header>

      {stepsContent}

      {/* Step 3: Preview & Apply */}
      <footer className="quick-config-footer">
        <div className="button-row">{footerActions}</div>
      </footer>

      {dialogs}
    </section>
  );
}

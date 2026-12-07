import { useId, useLayoutEffect, useRef, useState, type FormEvent } from 'react';
import { Check, ChevronDown, ListPlus, Lock, Plus } from 'lucide-react';
import { newId } from '../api';
import ModelBrandIcon from '../chat/ModelBrandIcon';
import { Button, Field, Modal, ModalFooter, Notice } from '../ui';
import { composingKey } from '../chat/ComposerSelectors';
import type { AgentConfigApi, AgentConfigError } from './api';
import { AUTH, PROTOCOL, incompatibility } from './labels';
import type { ApiAuth, ApiProtocol, ChannelModel, ChannelView, ChannelWrite, ChannelWriteReceipt, ConfigRuntime, HttpProxyUpdate, NativeChannelDraft, Preset, SecretUpdate } from './types';
import { useWrite } from './useWrite';
import { WriteStatus } from './WriteStatus';
import ChannelModelBatch from './ChannelModelBatch';
import ChannelModelList from './ChannelModelList';
import { channelModelIdProblem, channelModelsProblem, channelTextBytesProblem, mergeImportedModels } from './channelModels';
import NativeChannelDraftPicker from './NativeChannelDraftPicker';
import { ChannelHeaders, headerDrafts, headerProblem, headerUpdates, rebaseHeaderDrafts } from './ChannelHeaders';

const LOOPBACK = /^http:\/\/(localhost|127(?:\.\d{1,3}){3}|\[::1\])(?::\d+)?(?:\/|$)/i;

/** Mirrors the server's endpoint rule closely enough to explain a rejection before it is sent. */
export function endpointProblem(url: string, loopbackConfirmed: boolean): string | null {
  if (!url) return '请填写端点地址。';
  if (/[\s@?#\\]/.test(url)) return '端点不能包含空白、认证信息（@）、查询（?）或片段（#）。';
  try { if (!new URL(url).hostname) return '请填写完整的端点地址。'; } catch { return '请填写完整的 HTTPS 地址，或有效的本机回环 HTTP 地址。'; }
  if (url.startsWith('https://')) return null;
  if (url.startsWith('http://')) {
    if (!LOOPBACK.test(url)) return 'HTTP 只允许本机回环地址（localhost、127.x.x.x、[::1]）；其他地址请使用 HTTPS。';
    return loopbackConfirmed ? null : '使用本机回环 HTTP 前请勾选确认。';
  }
  return '端点必须以 https:// 开头（本机回环地址可用 http://）。';
}

function httpProxyProblem(value: string): string | null {
  if (!value) return null;
  const message = '代理应为 http:// 或 https:// 的主机与端口，不含账号、密码、路径、查询或片段。';
  if (value.length > 2048 || /[\s@?#\\%]/.test(value)) return message;
  const match = /^https?:\/\/(\[[\da-fA-F:.]+\]|[a-zA-Z\d.-]+)(?::(\d+))?\/?$/.exec(value);
  if (!match) return message;
  const [, host, port] = match;
  if (port && (Number(port) <= 0 || Number(port) > 65535)) return message;
  if (!host.startsWith('[') && (host.length > 253 || host.split('.').some(label => !label || label.length > 63 || label.startsWith('-') || label.endsWith('-')))) return message;
  try { new URL(value); } catch { return message; }
  return null;
}

function cleanText(value: string) { return !!value && value.trim() === value && !/[\u0000-\u001f\u007f]/.test(value); }

type Draft = { presetId: string; name: string; provider: string; protocol: ApiProtocol; baseUrl: string; auth: ApiAuth; httpProxy: string; models: ChannelModel[]; defaultModel: string | null };
type Issue = { field: 'name' | 'provider' | 'endpoint' | 'key' | 'headers' | 'proxy' | 'model' | 'loopback'; message: string };

function draftOf(channel?: ChannelView, imported: ChannelModel[] = [], runtime?: ConfigRuntime): Draft {
  const models = imported.length
    ? mergeImportedModels(channel?.models ?? [], imported).models
    : [...(channel?.models ?? [])];
  return {
    presetId: channel?.preset_id ?? '', name: channel?.name ?? '', provider: channel?.provider_label ?? '', protocol: channel?.protocol ?? (runtime === 'claude' ? 'anthropic-messages' : runtime === 'codex' ? 'openai-responses' : 'openai-chat'),
    baseUrl: channel?.base_url ?? '', auth: channel?.auth ?? (runtime === 'claude' ? 'x-api-key' : 'bearer'), httpProxy: channel?.http_proxy ?? '', models, defaultModel: channel?.default_model ?? null,
  };
}

/**
 * Create or edit one provider channel. The key is a write-only password field: it is sent once in the request body
 * (`key.op = set`) and is never shown again; leaving it empty while editing keeps the saved key. Header values
 * have their own keep/set/clear controls. Saving never writes a native Agent configuration.
 */
export function ChannelForm({ api, presets, initial, importedModels, targetAgent, usedBy, connected, onClose, onSaved, onLoadLatest, onFailure, nativeSources = [] }: {
  api: AgentConfigApi; presets: Preset[]; initial?: ChannelView; importedModels?: ChannelModel[]; usedBy: string[]; connected: boolean;
  targetAgent?: { runtime: ConfigRuntime; name: string };
  nativeSources?: { runtime: string; name: string }[];
  onClose: () => void; onSaved: (receipt: ChannelWriteReceipt) => void; onLoadLatest: (id: string) => Promise<ChannelView | null | undefined>; onFailure?: (error: AgentConfigError) => void;
}) {
  const editing = Boolean(initial && initial.version !== '0');
  const [channelId] = useState(() => initial?.id ?? newId('channel'));
  const [version, setVersion] = useState(initial?.version ?? '0'); const [base, setBase] = useState(() => (editing ? initial : undefined));
  const [draft, setDraft] = useState(() => draftOf(initial, importedModels, targetAgent?.runtime));
  const [key, setKey] = useState(''); const [loopback, setLoopback] = useState(() => Boolean(editing && initial?.base_url.startsWith('http://')));
  const [headers, setHeaders] = useState(() => headerDrafts(editing ? initial : undefined));
  const [proxyEdited, setProxyEdited] = useState(false);
  const [newModel, setNewModel] = useState(''); const [problem, setProblem] = useState<Issue | null>(null); const [latestNote, setLatestNote] = useState('');
  const [batchOpen, setBatchOpen] = useState(false); const [modelNotice, setModelNotice] = useState('');
  const [nativeNotice, setNativeNotice] = useState('');
  const [modelReveal, setModelReveal] = useState<{ id: string; request: number }>(); const revealSequence = useRef(0); const composing = useRef(false);
  const [latest, setLatest] = useState<ChannelView | null>(null); const [loadingLatest, setLoadingLatest] = useState(false);
  const root = useRef<HTMLFormElement>(null); const id = useId(); const saved = useRef(onSaved); saved.current = onSaved;
  const connectionDetails = useRef<HTMLDetailsElement>(null);
  const feedback = useRef<HTMLDivElement>(null); const conflictHeading = useRef<HTMLHeadingElement>(null);
  useLayoutEffect(() => {
    if (!problem) return;
    if ((problem.field === 'provider' || problem.field === 'headers' || problem.field === 'proxy') && connectionDetails.current) connectionDetails.current.open = true;
    root.current?.querySelector<HTMLElement>(`[data-channel-field="${problem.field}"]`)?.focus();
  }, [problem]);
  const field = (name: Issue['field']) => ({ 'data-channel-field': name, 'aria-invalid': problem?.field === name || undefined, 'aria-describedby': problem?.field === name ? `${id}-problem` : undefined });
  const errorFor = (name: Issue['field']) => problem?.field === name ? <p id={`${id}-problem`} className="settings-field-error" role="alert">{problem.message}</p> : null;
  const write = useWrite(api, onFailure);
  useLayoutEffect(() => {
    if (latest) { conflictHeading.current?.focus(); conflictHeading.current?.scrollIntoView?.({ block: 'start' }); }
    else if (write.error || latestNote) feedback.current?.focus();
  }, [latest, latestNote, write.error]);
  const savedKey = !!base?.key_mask;
  // A new custom connection can use its name as the provider label; edits retain the saved label independently.
  const provider = draft.provider || (!editing ? draft.name : '');
  function update(patch: Partial<Draft>) { if (patch.httpProxy !== undefined) setProxyEdited(true); setDraft(previous => ({ ...previous, ...patch })); setProblem(null); }
  function adoptNative(value: NativeChannelDraft) {
    if (write.locked) return;
    update({ presetId: '', name: value.name, provider: value.provider_label, protocol: value.protocol, baseUrl: value.base_url, auth: value.suggested_auth, httpProxy: '', models: value.models, defaultModel: value.default_model });
    setKey(''); setNewModel(''); setLoopback(false); setNativeNotice(value.suggested_auth === 'none' ? '已填入本机连接信息。' : '已填入本机连接信息，请填写密钥。');
    setHeaders([]);
    window.requestAnimationFrame(() => root.current?.querySelector<HTMLElement>(value.suggested_auth === 'none' ? '[data-channel-field="name"]' : '[data-channel-field="key"]')?.focus());
  }
  function choosePreset(id: string) {
    const preset = presets.find(item => item.id === id);
    if (!preset) { update({ presetId: '' }); return; }
    const previous = presets.find(item => item.id === draft.presetId);
    update({ presetId: preset.id, provider: preset.name, protocol: preset.protocol, baseUrl: preset.base_url, auth: preset.auth, name: !draft.name || draft.name === previous?.name ? preset.name : draft.name });
  }
  function chooseProtocol(protocol: ApiProtocol) {
    const defaultAuth = (value: ApiProtocol): ApiAuth => value === 'anthropic-messages' ? 'x-api-key' : 'bearer';
    update({ protocol, auth: draft.auth === defaultAuth(draft.protocol) ? defaultAuth(protocol) : draft.auth });
  }
  function addModel() {
    if (write.locked || batchOpen) return;
    const id = newModel.trim(); if (!id) return;
    const invalid = channelModelIdProblem(id); if (invalid) { setProblem({ field: 'model', message: invalid }); return; }
    if (key && id.includes(key)) { setProblem({ field: 'key', message: '密钥不能出现在模型编号中。' }); return; }
    if (draft.models.some(model => model.id === id)) { setProblem({ field: 'model', message: '此模型已在列表中。' }); return; }
    const models: ChannelModel[] = [...draft.models, { id, label: null, origin: 'manual', observed_at: null }];
    const limit = channelModelsProblem(models, draft.defaultModel ?? id); if (limit) { setProblem({ field: 'model', message: limit }); return; }
    update({ models, defaultModel: draft.defaultModel ?? id }); setNewModel('');
    setModelNotice('已添加 1 个模型'); setModelReveal({ id, request: ++revealSequence.current });
  }
  function addBatch(models: ChannelModel[]) {
    if (write.locked || !models.length) return;
    update({ models: [...draft.models, ...models], defaultModel: draft.defaultModel ?? models[0].id });
    setBatchOpen(false); setModelNotice(`已添加 ${models.length} 个模型`); setModelReveal({ id: models[0].id, request: ++revealSequence.current });
  }
  function removeModel(id: string) {
    const models = draft.models.filter(model => model.id !== id);
    update({ models, defaultModel: draft.defaultModel === id ? models[0]?.id ?? null : draft.defaultModel }); setModelNotice('');
  }
  function updateModel(id: string, patch: Partial<ChannelModel>) {
    const models = draft.models.map(model => (model.id === id ? { ...model, ...patch } : model));
    update({ models });
  }
  function keyUpdate(): SecretUpdate {
    if (draft.auth === 'none') return savedKey ? { op: 'clear' } : { op: 'keep' };
    return key ? { op: 'set', value: key } : { op: 'keep' };
  }
  function proxyUpdate(): HttpProxyUpdate {
    if (editing && !proxyEdited) return { op: 'keep' };
    return draft.httpProxy ? { op: 'set', url: draft.httpProxy } : { op: 'clear' };
  }
  function modelsForSave(): ChannelModel[] {
    const id = newModel.trim();
    return id && !draft.models.some(model => model.id === id) ? [...draft.models, { id, label: null, origin: 'manual', observed_at: null }] : draft.models;
  }
  function validate(models: ChannelModel[]): Issue | null {
    if (!cleanText(draft.name)) return { field: 'name', message: '请填写渠道名称，不要包含首尾空格或控制字符。' };
    const nameBytes = channelTextBytesProblem(draft.name, '渠道名称'); if (nameBytes) return { field: 'name', message: nameBytes };
    if (!cleanText(provider)) return { field: 'provider', message: '请填写提供方名称，不要包含首尾空格或控制字符。' };
    const providerBytes = channelTextBytesProblem(provider, '提供方名称'); if (providerBytes) return { field: 'provider', message: providerBytes };
    const endpoint = endpointProblem(draft.baseUrl, loopback); if (endpoint) return { field: LOOPBACK.test(draft.baseUrl) && !loopback ? 'loopback' : 'endpoint', message: endpoint };
    const proxyProblem = httpProxyProblem(draft.httpProxy); if (proxyProblem) return { field: 'proxy', message: proxyProblem };
    if (draft.auth !== 'none') {
      if (!key && !savedKey) return { field: 'key', message: '此认证方式需要密钥。' };
      if (key && !cleanText(key)) return { field: 'key', message: '密钥首尾不能有空格、换行或控制字符。' };
    }
    const modelsProblem = channelModelsProblem(models, draft.defaultModel ?? (newModel.trim() || null));
    if (modelsProblem) return { field: 'model', message: modelsProblem };
    const headersProblem = headerProblem(headers, draft.auth);
    if (headersProblem) return { field: 'headers', message: headersProblem };
    if (key && (draft.baseUrl.includes(key) || draft.httpProxy.includes(key) || models.some(model => model.id.includes(key)) || newModel.includes(key))) return { field: 'key', message: '密钥不能出现在端点、代理或模型编号中。' };
    return null;
  }
  async function loadLatest() {
    if (loadingLatest) return; setLoadingLatest(true);
    try {
      const next = await onLoadLatest(channelId);
      if (next === undefined) { setLatestNote('暂时无法读取最新版本，请稍后再试。'); return; }
      if (!next) { setLatestNote('此渠道已不存在，无法保存这些修改。'); return; }
      setLatest(next); setLatestNote('你的修改仍保留，请核对最新内容后选择要使用的版本。');
    } catch { setLatestNote('暂时无法读取最新版本，请稍后再试。'); }
    finally { setLoadingLatest(false); }
  }
  function submit(event: FormEvent) {
    event.preventDefault(); if (composing.current || batchOpen || !connected || write.locked || latest || write.error?.code === 'version_conflict') return;
    const models = modelsForSave(); const invalid = validate(models); if (invalid) { setProblem(invalid); return; }
    const typedModel = newModel.trim();
    const body: ChannelWrite = {
      command_id: newId('command'), expected_version: version, name: draft.name, preset_id: draft.presetId || null, provider_label: provider,
      protocol: draft.protocol, base_url: draft.baseUrl, auth: draft.auth, key: keyUpdate(), models,
      default_model: draft.defaultModel ?? (typedModel || null), allow_loopback_http: draft.baseUrl.startsWith('http://') && loopback,
      ...(headers.length ? { headers: headerUpdates(headers) } : {}),
      http_proxy: proxyUpdate(),
    };
    setLatestNote('');
    write.run(body.command_id, client => client.putChannel(channelId, body),
      operation => operation.kind === 'channel_write' && operation.receipt.command_id === body.command_id ? operation.receipt : null,
      receipt => { setKey(''); setHeaders(headerDrafts(receipt.channel)); setDraft(previous => ({ ...previous, httpProxy: receipt.channel.http_proxy ?? '' })); setProxyEdited(false); saved.current(receipt); });
  }
  const conflict = write.error?.code === 'version_conflict';
  const protocolProblem = targetAgent ? incompatibility(targetAgent.runtime, { protocol: draft.protocol, auth: draft.auth, default_model: 'selected', key_mask: 'saved', header_masks: Object.fromEntries(headers.filter(row => row.mode !== 'clear').map(row => [row.name, '••••••••'])) }) : null;
  return <><Modal title={editing && initial ? `编辑渠道 · ${initial.name}` : targetAgent ? `为 ${targetAgent.name} 新建渠道` : '新建渠道'} onClose={onClose} closeDisabled={write.locked || batchOpen} wide className="channel-form-modal">
    <form ref={root} className="editor-form" onSubmit={submit} onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }} onKeyDown={event => { composingKey(event, composing.current); }} noValidate>
      <div className="modal-body settings-form">
        {!editing && <NativeChannelDraftPicker api={api} sources={nativeSources} initialRuntime={targetAgent?.runtime} connected={connected} disabled={write.locked} onAdopt={adoptNative}/>}
        {nativeNotice && <p className="native-channel-draft-adopted" role="status">{nativeNotice}</p>}
        {usedBy.length > 0 && <Notice tone="info" compact>{usedBy.join('、')} 正在使用此渠道，修改后重新应用即可生效。</Notice>}
        <fieldset className="settings-form-layout" disabled={write.locked}>
          <section className="form-fields settings-connection-fields" aria-label="渠道连接">
          <div className="settings-preset-picker"><span className="settings-form-label">提供方</span><div className="settings-preset-options" role="group" aria-label="提供方预设">
            {presets.map(preset => <button key={preset.id} type="button" aria-pressed={draft.presetId === preset.id} onClick={() => choosePreset(preset.id)}><span>{preset.name}</span>{draft.presetId === preset.id && <Check size={14}/>}</button>)}
            <button type="button" aria-pressed={!draft.presetId} onClick={() => choosePreset('')}><span>自定义</span>{!draft.presetId && <Check size={14}/>}</button>
          </div></div>
          <div><Field label="渠道名称"><input {...field('name')} data-autofocus value={draft.name} maxLength={160} onChange={event => update({ name: event.target.value })} autoComplete="off" required/></Field>{errorFor('name')}</div>
          <div><Field label="API 地址">
            <input {...field('endpoint')} value={draft.baseUrl} inputMode="url" spellCheck={false} autoComplete="off" placeholder="https://api.example.com/v1" onChange={event => update({ baseUrl: event.target.value })} required/>
          </Field>{errorFor('endpoint')}</div>
          {draft.baseUrl.startsWith('http://') && <div><label className="profile-check"><input {...field('loopback')} type="checkbox" checked={loopback} onChange={event => { setLoopback(event.target.checked); setProblem(null); }}/><span>使用本机 HTTP 连接（不加密）</span></label>{errorFor('loopback')}</div>}
          {draft.auth === 'none'
            ? savedKey && <p className="choice-help">保存后会清除此渠道已保存的密钥。</p>
            : <div className="settings-key-field"><Field label="API 密钥" hint={savedKey ? `已保存 ${base?.key_mask}` : undefined}>
              <div className="settings-key-input-wrap">
                <Lock size={14} className="settings-key-icon" aria-hidden="true"/>
                <input {...field('key')} className="settings-key-input" type="password" value={key} autoComplete="new-password" spellCheck={false} autoCapitalize="off" placeholder={savedKey ? '留空保留现有密钥' : '粘贴 API 密钥'} onChange={event => { setKey(event.target.value); setProblem(null); }}/>
              </div>
            </Field>{errorFor('key')}</div>}
          </section>
          <section className="settings-models channel-form-models" aria-label="模型">
            <div className="channel-form-models-head">
              <span className="settings-form-label">模型{draft.models.length > 0 && <span className="channel-form-count">{draft.models.length}</span>}</span>
              {draft.defaultModel && (
                <span className="channel-default-model-chip" title={`默认模型：${draft.defaultModel}`}>
                  <ModelBrandIcon model={draft.defaultModel} size={13} />
                  <code>{draft.defaultModel}</code>
                </span>
              )}
              {modelNotice && <span className="channel-model-added" role="status">{modelNotice}</span>}
              <Button size="sm" variant="quiet" icon={<ListPlus size={14}/>} onClick={() => setBatchOpen(true)}>批量添加</Button>
            </div>
            <div className="inline-connect"><Field label={<span className="sr-only">模型 ID</span>}><input {...field('model')} value={newModel} spellCheck={false} autoComplete="off" placeholder="输入模型 ID，按 Enter 添加" onChange={event => { setNewModel(event.target.value); setProblem(null); }} onKeyDown={event => { if (composingKey(event, composing.current)) return; if (event.key === 'Enter') { event.preventDefault(); event.stopPropagation(); addModel(); } }}/></Field><Button icon={<Plus size={14}/>} disabled={!newModel.trim()} onClick={addModel}>添加</Button></div>{errorFor('model')}
            <ChannelModelList models={draft.models} defaultModel={draft.defaultModel} disabled={write.locked} onDefaultChange={id => update({ defaultModel: id })} onRemove={removeModel} onUpdateModel={updateModel} reveal={modelReveal}/>
          </section>
          <details ref={connectionDetails} className="settings-connection-details">
            <summary><span>更多设置</span><span>{PROTOCOL[draft.protocol]}<ChevronDown size={14} aria-hidden/></span></summary>
            <div className="form-fields">
              <Field label="协议"><select value={draft.protocol} onChange={event => chooseProtocol(event.target.value as ApiProtocol)}>{Object.entries(PROTOCOL).map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select></Field>
              <Field label="认证方式"><select value={draft.auth} onChange={event => update({ auth: event.target.value as ApiAuth })}>{Object.entries(AUTH).map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select></Field>
              <div><Field label="提供方名称"><input {...field('provider')} value={draft.provider} placeholder={!editing ? draft.name || '默认与渠道名称相同' : undefined} maxLength={160} onChange={event => update({ provider: event.target.value })} autoComplete="off" required={editing}/></Field>{errorFor('provider')}</div>
              <div className="channel-check-proxy"><Field label="Lab 检查代理（可选）" hint="留空直连"><input {...field('proxy')} value={draft.httpProxy} maxLength={2048} inputMode="url" spellCheck={false} autoComplete="off" placeholder="http://127.0.0.1:7890" onChange={event => update({ httpProxy: event.target.value })}/></Field>{errorFor('proxy')}</div>
              <ChannelHeaders rows={headers} onChange={rows => { setHeaders(rows); setProblem(null); }} disabled={write.locked} invalid={problem?.field === 'headers'} describedBy={problem?.field === 'headers' ? `${id}-problem` : undefined}/>{errorFor('headers')}
            </div>
          </details>
          {protocolProblem && <p className="settings-field-error">{protocolProblem} 可在更多设置中调整。</p>}
        </fieldset>
        <div ref={feedback} tabIndex={-1} className="settings-focus-target">
        {latestNote && <Notice tone="info" role="status">{latestNote}</Notice>}
        {latest && <section className="settings-conflict-review"><h3 ref={conflictHeading} tabIndex={-1} className="settings-focus-target">最新保存版本 v{latest.version}</h3><dl className="settings-facts"><div><dt>名称与提供方</dt><dd>{latest.name} · {latest.provider_label}</dd></div><div><dt>协议与认证</dt><dd>{PROTOCOL[latest.protocol]} · {AUTH[latest.auth]} · {latest.key_mask ? `密钥已保存（${latest.key_mask}）` : '未保存密钥'}</dd></div><div><dt>端点</dt><dd><code>{latest.base_url}</code></dd></div><div><dt>Lab 检查代理</dt><dd>{latest.http_proxy ? <code>{latest.http_proxy}</code> : '直连'}</dd></div>{Object.keys(latest.header_masks ?? {}).length > 0 && <div><dt>请求头</dt><dd>{Object.keys(latest.header_masks ?? {}).join('、')}（值已掩码）</dd></div>}</dl><ChannelModelList key={latest.version} models={latest.models} defaultModel={latest.default_model}/><div className="button-row"><Button onClick={() => { if (!proxyEdited) setDraft(previous => ({ ...previous, httpProxy: latest.http_proxy ?? '' })); setHeaders(rows => rebaseHeaderDrafts(rows, latest)); setBase(latest); setVersion(latest.version); setLatest(null); write.clear(); setLatestNote('已核对最新版本，下一次保存将使用当前表单。'); }}>保留当前编辑</Button><Button variant="quiet" onClick={() => { setDraft(draftOf(latest)); setProxyEdited(false); setHeaders(headerDrafts(latest)); setBase(latest); setVersion(latest.version); setLoopback(latest.base_url.startsWith('http://')); setKey(''); setNewModel(''); setModelNotice(''); setModelReveal(undefined); setLatest(null); write.clear(); setLatestNote('已载入最新内容，可继续编辑。'); }}>改用最新内容</Button></div></section>}
        {!latest && <WriteStatus write={write} summary={conflict ? '渠道已在别处修改或删除，你的填写内容仍保留。' : write.error?.code === 'invalid_config' ? '请核对名称、端点、代理、认证与密钥、请求头和模型编号。' : '保存失败，请重试。'} hint={conflict ? <Button size="sm" className="settings-inline-actions" disabled={loadingLatest} onClick={() => void loadLatest()}>载入最新版本</Button> : undefined}/>}
        </div>
      </div>
      <ModalFooter context={batchOpen ? '先确认或取消批量添加' : headers.length ? '密钥及请求头值仅保存在本机，只显示掩码' : '密钥仅保存在本机，只显示掩码'}><Button variant="secondary" onClick={onClose} disabled={write.locked || batchOpen}>取消</Button><Button type="submit" variant="primary" busy={write.busy} disabled={!connected || write.locked || conflict || !!latest || batchOpen}>{targetAgent ? '保存并继续' : editing ? '保存修改' : '创建渠道'}</Button></ModalFooter>
    </form>
  </Modal>{batchOpen && <ChannelModelBatch models={draft.models} privateKey={key} disabled={write.locked} onClose={() => setBatchOpen(false)} onConfirm={addBatch}/>}</>;
}

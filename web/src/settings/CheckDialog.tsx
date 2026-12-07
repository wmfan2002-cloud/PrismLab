import { useEffect, useRef, useState } from 'react';
import { Globe, HardDrive, ReceiptText, RefreshCw } from 'lucide-react';
import { Button, Field, InlineLoading, Modal, ModalFooter, Notice, StatusChip } from '../ui';
import { asConfigError, type AgentConfigApi, type AgentConfigError } from './api';
import { CHECK_KIND, CONDITION_STATUS, OPERATION, PROTOCOL, RUNTIME, SOURCE, checkCodeKnown, checkCodeLabel, conditionLabel } from './labels';
import type { ChannelModel, ChannelView, CheckKind, CheckPreview, CheckRequest, CheckSource, CheckView, ConfigRuntime } from './types';
import { useCheckRun } from './usePoll';
import { WriteStatus } from './WriteStatus';
import { ErrorNotice } from './ErrorNotice';
import { ModelCapabilityBadges } from './ChannelModelList';
import AgentCombobox from '../chat/AgentCombobox';
import TechnicalDetails from '../chat/TechnicalDetails';

const KIND_ICON = { local_conditions: HardDrive, models: Globe, minimal_request: ReceiptText } as const;

/** The recorded result of one check; `stalled` means automatic re-reading stopped while it was still sending. */
export function CheckResult({ view, stalled, onRefresh }: { view: CheckView; stalled: boolean; onRefresh: () => void }) {
  const state = OPERATION[view.state];
  const conditionsOnly = view.state === 'failed' && view.code === 'conditions_unknown';
  return <div className="settings-check-result" aria-live="polite">
    <div className="settings-result-head"><strong>{CHECK_KIND[view.request.kind].label}</strong>
      <StatusChip tone={conditionsOnly ? 'neutral' : state.tone} dot>{conditionsOnly ? '未发现阻断' : state.label}</StatusChip>
      {view.state !== 'sending' && <span className="choice-help">耗时 {view.elapsed_ms} ms · {view.base_host}{view.model ? ` · ${view.model}` : ''}</span>}</div>
    {view.state === 'sending' && (stalled ? <Notice tone="warning" compact>检查仍在进行，已停止自动刷新。<Button size="sm" variant="quiet" icon={<RefreshCw size={14}/>} onClick={onRefresh}>刷新状态</Button></Notice> : <InlineLoading>正在等待检查结果…</InlineLoading>)}
    {view.code && <p className="settings-check-code">{checkCodeLabel(view.code)}</p>}
    {view.code && !checkCodeKnown(view.code) && <TechnicalDetails label="详情" values={{ 结果代码: view.code }}/>}
    {view.request.kind !== 'local_conditions' && <dl className="settings-facts"><div><dt>本次连接</dt><dd className="settings-check-route">{view.connection_route?.kind === 'http_proxy' ? <><span>经 CONNECT 代理</span><code>{view.connection_route.origin}</code></> : '直连'}</dd></div></dl>}
    {view.connection_route?.kind === 'http_proxy' && (view.state === 'failed' || view.state === 'outcome_unknown') && <p className="choice-help">不会自动改为直连重发。</p>}
    {view.state === 'outcome_unknown' && view.request.kind === 'minimal_request' && <Notice tone="warning" compact>上次请求可能已经发送并计费。</Notice>}
    {view.local_conditions.length > 0 && <ul className="settings-conditions">{view.local_conditions.map(item => <li key={item.code}><span>{conditionLabel(item.code)}</span><StatusChip tone={CONDITION_STATUS[item.status].tone}>{CONDITION_STATUS[item.status].label}</StatusChip></li>)}</ul>}
  </div>;
}

/**
 * Three separately confirmed checks of one saved channel. The local check needs no network confirmation; the model
 * list and the minimal request show the server's preview (target, key use, possible charge) and are only sent after
 * explicit confirmation. A sent check is followed by reading its recorded status, never by re-sending it.
 */
export function CheckDialog({ api, channel, writers, connected, onClose, onImportModels, onFailure, initialKind = 'local_conditions', autoPreview = false }: {
  api: AgentConfigApi; channel: ChannelView; writers: ConfigRuntime[]; connected: boolean; onClose: () => void;
  onImportModels: (models: ChannelModel[]) => void; onFailure?: (error: AgentConfigError) => void;
  initialKind?: CheckKind; autoPreview?: boolean;
}) {
  const [kind, setKind] = useState<CheckKind>(initialKind); const [runtime, setRuntime] = useState<ConfigRuntime | ''>('');
  const [source, setSource] = useState<CheckSource>('direct_local'); const [model, setModel] = useState(channel.default_model ?? channel.models[0]?.id ?? '');
  const [preview, setPreview] = useState<CheckPreview | null>(null); const [previewing, setPreviewing] = useState(false); const [previewError, setPreviewError] = useState<AgentConfigError | null>(null);
  const [expired, setExpired] = useState(false); const [network, setNetwork] = useState(false); const [charge, setCharge] = useState(false);
  const [charged, setCharged] = useState(false);
  const run = useCheckRun(api, onFailure); const view = run.view;
  // The run button is replaced by the recorded result: move focus there so keyboard users are not left on the page.
  const outcome = useRef<HTMLDivElement>(null); const shown = view?.check_id;
  const previewSeqRef = useRef(0);
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      previewSeqRef.current += 1;
    };
  }, []);
  useEffect(() => { if (shown) outcome.current?.focus(); }, [shown]);
  useEffect(() => {
    if (!preview) return; setExpired(false);
    const timer = window.setTimeout(() => setExpired(true), preview.valid_for_seconds * 1000); return () => window.clearTimeout(timer);
  }, [preview]);
  useEffect(() => {
    if (autoPreview && initialKind !== 'local_conditions' && connected) void previewRequest();
  }, []);
  const request = (): CheckRequest => ({
    channel_id: channel.id, channel_version: channel.version, kind,
    runtime: kind === 'local_conditions' && runtime ? runtime : null, source: kind === 'local_conditions' && runtime ? source : null,
    model: kind === 'minimal_request' ? model.trim() || null : null,
  });
  function choose(next: CheckKind) {
    previewSeqRef.current += 1;
    setPreviewing(false);
    setKind(next); setPreview(null); setPreviewError(null); setExpired(false); setNetwork(false); setCharge(false); run.write.clear();
  }
  async function previewRequest() {
    const seq = ++previewSeqRef.current;
    setPreview(null); setExpired(false); setPreviewing(true); setPreviewError(null); setNetwork(false); setCharge(false);
    try {
      const nextPreview = await api.checkPreview(request());
      if (!mountedRef.current || seq !== previewSeqRef.current) return;
      setPreview(nextPreview);
    } catch (error) {
      if (!mountedRef.current || seq !== previewSeqRef.current) return;
      const next = asConfigError(error); setPreviewError(next); onFailure?.(next);
    } finally {
      if (mountedRef.current && seq === previewSeqRef.current) setPreviewing(false);
    }
  }
  function send() {
    if (!connected || run.write.locked) return;
    if (kind === 'local_conditions') { run.start({ expected_version: channel.version, request: request(), preview_id: null, confirm_network: false, confirm_possible_charge: false }); return; }
    if (!preview || expired || !network || (preview.possible_charge && !charge)) return;
    run.start({ expected_version: channel.version, request: preview.request, preview_id: preview.preview_id, confirm_network: true, confirm_possible_charge: preview.possible_charge && charge });
  }
  function again() {
    previewSeqRef.current += 1;
    setPreviewing(false);
    if (view?.request.kind === 'minimal_request' && view.state !== 'failed') setCharged(true);
    run.reset(); setPreview(null); setPreviewError(null); setExpired(false); setNetwork(false); setCharge(false);
  }
  const needsModel = kind === 'minimal_request' && !model.trim();
  const stale = run.write.error && ['preview_expired', 'preview_stale'].includes(run.write.error.code);
  const importable = view?.state === 'succeeded' && view.request.kind === 'models' && view.models.length > 0;
  return <Modal title={`测试渠道 · ${channel.name}`} onClose={onClose} closeDisabled={run.write.locked || previewing} wide>
    <div className="modal-body settings-check">
      <p className="form-intro">渠道版本 v{channel.version} · {PROTOCOL[channel.protocol]} · {channel.base_url}</p>
      {view ? <div ref={outcome} tabIndex={-1} className="settings-focus-target">
        <CheckResult view={view} stalled={run.stalled} onRefresh={() => void run.refresh()}/>
        {run.readError && <ErrorNotice tone="error" compact summary="暂时无法读取检查状态，请稍后刷新。" detail={run.readError}/>}
        {importable && <div className="settings-model-preview"><p>获取到 {view.models.length} 个模型{view.models.length > 12 ? '，以下显示前 12 个' : ''}：</p><ul>{view.models.slice(0, 12).map(item => <li key={item.id} className="settings-model-preview-item"><span className="mono">{item.id}</span><ModelCapabilityBadges model={item} /></li>)}</ul>
          <Button size="sm" onClick={() => onImportModels(view.models)}>导入模型…</Button></div>}
      </div> : <>
        <fieldset className="settings-check-kinds" disabled={run.write.locked || previewing}><legend className="sr-only">检查类型</legend>
          {(Object.keys(CHECK_KIND) as CheckKind[]).map(item => { const Icon = KIND_ICON[item]; return <label key={item} className={`settings-choice ${kind === item ? 'selected' : ''}`}>
            <input type="radio" name="check-kind" checked={kind === item} onChange={() => choose(item)}/><Icon size={16} aria-hidden/><span><strong>{CHECK_KIND[item].label}</strong><small>{CHECK_KIND[item].summary}</small></span>
          </label>; })}
        </fieldset>
        {charged && kind === 'minimal_request' && <Notice tone="warning" compact>上次的最小请求可能已经发送并计费；再次发送会再次计费。</Notice>}
        {kind === 'local_conditions' && <div className="field-columns">
          <div><AgentCombobox label="核对的 Agent" value={runtime} onChange={value => setRuntime(value as ConfigRuntime | '')} disabled={run.write.locked} options={[{ id: '', name: '不指定 Agent' }, ...writers.map(item => ({ id: item, name: RUNTIME[item], runtime: item }))]}/></div>
          {runtime && <Field label="配置来源"><select value={source} onChange={event => setSource(event.target.value as CheckSource)} disabled={run.write.locked}>{Object.entries(SOURCE).map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select></Field>}
        </div>}
        {kind === 'minimal_request' && <Field label="模型">
          <input list={`${channel.id}-models`} value={model} spellCheck={false} autoComplete="off" onChange={event => { previewSeqRef.current += 1; setModel(event.target.value); setPreview(null); setPreviewError(null); }} disabled={run.write.locked}/>
          <datalist id={`${channel.id}-models`}>{channel.models.map(item => <option key={item.id} value={item.id}/>)}</datalist>
        </Field>}
        {previewError && <ErrorNotice tone="error" role="alert" summary="预览失败，请重试。" detail={previewError}/>}
        {kind !== 'local_conditions' && !preview && (
          <Button className="settings-inline-actions" busy={previewing} disabled={!connected || previewing || needsModel} onClick={() => void previewRequest()}>预览请求</Button>
        )}
        {preview && <section className="settings-confirm" aria-label="请求预览">
          <dl className="settings-facts">
            <div><dt>目标</dt><dd><code>{preview.target_origin}{preview.target_path}</code></dd></div>
            <div><dt>连接途径</dt><dd className="settings-check-route">{preview.connection_route?.kind === 'http_proxy' ? <><span>经 CONNECT 代理</span><code>{preview.connection_route.origin}</code></> : '直连'}</dd></div>
            <div><dt>协议</dt><dd>{PROTOCOL[preview.protocol]}</dd></div>
            {preview.request.model && <div><dt>模型</dt><dd className="mono">{preview.request.model}</dd></div>}
            <div><dt>密钥</dt><dd>{channel.auth === 'none' ? Object.keys(channel.header_masks ?? {}).length ? '不发送渠道 API 密钥' : '无认证，不发送密钥' : '使用此渠道保存的密钥（不显示）'}</dd></div>
            {Object.keys(channel.header_masks ?? {}).length > 0 && <div><dt>请求头</dt><dd>{Object.keys(channel.header_masks ?? {}).join('、')}（携带保存值，不显示）</dd></div>}
            <div><dt>费用</dt><dd>{preview.possible_charge ? '可能产生费用' : '通常不计费'}</dd></div>
          </dl>
          {expired ? <Notice tone="warning" compact>预览已过期，请重新预览。<Button size="sm" variant="quiet" onClick={() => void previewRequest()}>重新预览</Button></Notice>
            : <p className="choice-help">预览 {preview.valid_for_seconds} 秒内有效，确认前不会联网。</p>}
          <label className="profile-check"><input type="checkbox" checked={network} disabled={expired || run.write.locked} onChange={event => setNetwork(event.target.checked)}/><span>我确认{preview.connection_route?.kind === 'http_proxy' ? <>通过代理 <code>{preview.connection_route.origin}</code></> : '直连'}向 {preview.target_origin} 发送请求{channel.auth === 'none' ? '' : '，并使用此渠道的密钥'}</span></label>
          {preview.possible_charge && <label className="profile-check"><input type="checkbox" checked={charge} disabled={expired || run.write.locked} onChange={event => setCharge(event.target.checked)}/><span>我知道这次最小请求可能产生费用，且只会发送一次</span></label>}
        </section>}
      </>}
      <WriteStatus write={run.write} retry={false} summary={stale ? '预览已失效，请重新预览。' : run.write.error?.code === 'version_conflict' ? '渠道已更新，请关闭后按最新版本重新测试。' : '检查没有开始，请重试。'} hint={stale ? <Button size="sm" className="settings-inline-actions" onClick={() => { run.write.clear(); void previewRequest(); }}>重新预览</Button> : undefined}/>
    </div>
    <ModalFooter>{view && view.state !== 'sending' && <Button onClick={again}>再次测试</Button>}
      <Button variant="secondary" onClick={onClose} disabled={run.write.locked || previewing}>关闭</Button>
      {!view && (kind === 'local_conditions'
        ? <Button variant="primary" busy={run.write.busy} disabled={!connected || run.write.locked} onClick={send}>运行本地检查</Button>
        : preview && <Button variant={preview.possible_charge ? 'danger' : 'primary'} busy={run.write.busy} disabled={!connected || run.write.locked || expired || !network || (preview.possible_charge && !charge)} onClick={send}>{preview.possible_charge ? '确认发送' : '确认联网获取'}</Button>)}
    </ModalFooter>
  </Modal>;
}

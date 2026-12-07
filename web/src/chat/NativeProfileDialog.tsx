import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { CheckCircle2, ChevronDown, FileText, KeyRound, LockKeyhole, Monitor, RefreshCw } from 'lucide-react';
import { ApiClient, ApiError, asApiError, newId } from '../api';
import { CHANNEL_SETTINGS, requestNavigationAfterClose } from '../shell/Navigation';
import { Button, IconButton, ModalFooter, Notice, errorDetail } from '../ui';
import AgentInstallDialog from '../settings/AgentInstallDialog';
import NativeLoginTerminal from '../settings/NativeLoginTerminal';
import { sameDraftValue } from '../drafts/store';
import CommandNotice from './CommandNotice';
import AgentVersionEvidence from './AgentVersionEvidence';
import { displayPath, instanceRuntimeLabel } from './labels';
import { displayInstanceModel } from './runtimeModel';
import { useCommand, useLatest } from './useCommand';
import { useLabWork } from '../labActivity';
import type { AgentInstance, NativeProfilePreview, NativeProfileSelection, NativeProfileState } from './types';
import { ContextSurface } from '../ui/ContextSurface';

type SourceKind = NativeProfileSelection['source']['kind'];
const DIRECT = { value: 'direct_local', label: '沿用本机配置（推荐）', detail: '直接使用本机已有登录与模型，不修改原配置。' } as const;
const ISOLATED = [
  { value: 'private_login', label: '独立环境登录', detail: '在 Lab 私有目录单独登录，不读取本机凭据。' },
  { value: 'copy_local', label: '复制本机配置', detail: '按需复制选定文件到 Lab 私有目录。' },
  { value: 'environment_only', label: '仅用进程环境', detail: '仅使用进程环境变量，不复制任何文件。' },
] as const;
const SOURCES = [DIRECT, ...ISOLATED];
type Inspection = { key: string; selection: NativeProfileSelection; value: NativeProfilePreview };

export default function NativeProfileDialog({ api, projectId, instance, connected, onClose, onSaved, onFailure, onRefresh, onManageChannels, active = true, navigationError, setupProgress, embedded = false }: {
  api: ApiClient; projectId: string; instance: AgentInstance; connected: boolean; onClose: () => void;
  onSaved: (instance: AgentInstance) => void; onFailure: (error: ApiError) => void; onRefresh: () => Promise<void>;
  onManageChannels?: () => void;
  active?: boolean; navigationError?: string;
  setupProgress?: ReactNode; embedded?: boolean;
}) {
  const apiRef = useLatest(api); const failureRef = useLatest(onFailure); const command = useCommand(onFailure);
  const opener = useRef(document.activeElement instanceof HTMLElement ? document.activeElement : null);
  const body = useRef<HTMLDivElement>(null); const [install, setInstall] = useState(false);
  // Polling must not turn an old choice into permission to overwrite a newer instance revision.
  const [base, setBase] = useState(instance);
  const initialized = useRef(false); const previewSequence = useRef(0);
  const [state, setState] = useState<NativeProfileState | null>(null);
  const stateKey = JSON.stringify([projectId, api.conversationId, instance.instance_id, instance.version]);
  const [stateOwner, setStateOwner] = useState<{ api: ApiClient; key: string } | null>(null);
  const [loading, setLoading] = useState(true); const [readError, setReadError] = useState(''); const [readAttempt, setReadAttempt] = useState(0);
  const [kind, setKind] = useState<SourceKind>('direct_local'); const [advanced, setAdvanced] = useState(false);
  const [sourceRoot, setSourceRoot] = useState(''); const [globalConfig, setGlobalConfig] = useState('');
  const [includeTools, setIncludeTools] = useState(false); const [wantCredentials, setWantCredentials] = useState(false);
  const [inspection, setInspection] = useState<Inspection | null>(null); const [inspecting, setInspecting] = useState(false); const [previewError, setPreviewError] = useState('');
  const [inspectionAttempt, setInspectionAttempt] = useState(0);
  const [copyConfiguration, setCopyConfiguration] = useState(false); const [copyCredentials, setCopyCredentials] = useState(false);
  const direct = kind === 'direct_local'; const copying = kind === 'copy_local';
  const selection = useMemo<NativeProfileSelection>(() => ({
    runtime: base.runtime as NativeProfileSelection['runtime'],
    source: kind === 'copy_local' ? { kind, source_root: sourceRoot.trim(), global_config_file: globalConfig.trim() || null, include_tools: includeTools, copy_file_credentials: wantCredentials } : { kind },
  }), [base.runtime, kind, sourceRoot, globalConfig, includeTools, wantCredentials]);
  const previewKey = JSON.stringify([base.version, selection]);
  const prepared = inspection?.key === previewKey ? inspection : null;
  const preview = prepared?.value;
  const modes = preview ? [preview.capabilities.automatic && '自动模式', preview.capabilities.fine && '精细模式', preview.capabilities.summary_only && '只汇总模式'].filter(Boolean) : [];
  const sourceReady = active && !!state && stateOwner?.api === api && stateOwner.key === stateKey && !loading && !readError;
  const executable = state?.executable;
  const entryReady = !executable || executable.availability === 'available';
  const canInspect = sourceReady && entryReady && !install;
  const savedSelection = state?.selection ? {
    runtime: state.selection.runtime,
    source: state.selection.source.kind === 'copy_local' ? { ...state.selection.source, global_config_file: state.selection.source.global_config_file ?? null } : state.selection.source,
  } : null;
  const loginReady = sourceReady && !!state?.configured && !!savedSelection && sameDraftValue(selection, savedSelection);
  useLabWork(`${instance.label} 的配置草稿`, 'draft', !active);

  useEffect(() => {
    if (!active) { setLoading(true); invalidateInspection(); return; }
    let live = true; setLoading(true); setReadError('');
    void api.nativeProfile(projectId, instance.instance_id).then(next => {
      if (!live) return;
      setState(next); setStateOwner({ api, key: stateKey });
      if (initialized.current) return;
      initialized.current = true;
      const source = next.selection?.source;
      setKind(source?.kind ?? 'direct_local'); setAdvanced(!!source && source.kind !== 'direct_local');
      if (source?.kind === 'copy_local') {
        setSourceRoot(source.source_root); setGlobalConfig(source.global_config_file ?? '');
        setIncludeTools(source.include_tools); setWantCredentials(source.copy_file_credentials);
      } else if (next.suggested_source) {
        setSourceRoot(next.suggested_source.source_root); setGlobalConfig(next.suggested_source.global_config_file ?? '');
      }
    }).catch(failure => {
      if (!live) return;
      const next = asApiError(failure); setReadError(errorDetail(failure)); failureRef.current(next);
    }).finally(() => { if (live) setLoading(false); });
    return () => { live = false; };
  }, [api, projectId, instance.instance_id, instance.version, readAttempt, active]);

  function invalidateInspection() {
    previewSequence.current += 1; setInspection(null); setInspecting(false); setPreviewError('');
    setCopyConfiguration(false); setCopyCredentials(false);
  }
  function changed() {
    invalidateInspection();
    if (!command.conflict) command.clear();
  }
  async function inspect() {
    if (!connected || !canInspect || command.locked || (copying && !sourceRoot.trim())) return;
    const request = ++previewSequence.current; const chosen = selection; const key = previewKey;
    setInspecting(true); setPreviewError(''); setInspection(null); setCopyConfiguration(false); setCopyCredentials(false);
    try {
      const value = await apiRef.current.previewNativeProfile(projectId, base.instance_id, chosen);
      if (request === previewSequence.current) setInspection({ key, selection: chosen, value });
    } catch (failure) {
      if (request !== previewSequence.current) return;
      const next = asApiError(failure); setPreviewError(errorDetail(failure)); failureRef.current(next);
    } finally { if (request === previewSequence.current) setInspecting(false); }
  }
  // Non-copying sources need only a read-only metadata check, not another user decision.
  useEffect(() => {
    if (!command.locked) {
      invalidateInspection();
      if (canInspect && connected && !copying) void inspect();
    }
    return () => { previewSequence.current += 1; };
  }, [api, projectId, base.instance_id, previewKey, canInspect, connected, inspectionAttempt]);

  const consentsReady = !copying || (copyConfiguration && (!wantCredentials || copyCredentials));
  const canSave = connected && canInspect && !!prepared && !inspecting && !command.locked && !command.conflict && consentsReady;
  function save() {
    if (!canSave || !prepared) return;
    const body = { command_id: newId('command'), expected_version: base.version, selection: prepared.selection,
      consent: { copy_configuration: copying && copyConfiguration, copy_file_credentials: copying && wantCredentials && copyCredentials } };
    command.execute(() => apiRef.current.saveNativeProfile(projectId, base.instance_id, body), onSaved);
  }
  async function review() {
    const [directory, next] = await Promise.all([apiRef.current.instances(projectId), apiRef.current.nativeProfile(projectId, base.instance_id)]);
    const latest = directory.items.find(item => item.instance_id === base.instance_id);
    if (!latest) throw new ApiError('not_found', '此实例已不在当前对话中，请重新选择。', 404);
    await onRefresh();
    changed(); setBase(latest); setState(next); setReadError(''); setInspectionAttempt(value => value + 1);
  }
  function manageChannels() {
    if (onManageChannels) onManageChannels();
    else { onClose(); requestNavigationAfterClose(CHANNEL_SETTINGS); }
  }
  function recheckEntry() { setLoading(true); setReadAttempt(value => value + 1); }
  function openInstall() { setInstall(true); recheckEntry(); }
  const option = (source: { value: SourceKind; label: string; detail: string }) => <label key={source.value}>
    <input type="radio" name="profile-source" value={source.value} checked={kind === source.value} onChange={() => { setKind(source.value); changed(); }}/>
    <span><strong>{source.label}</strong><small>{source.detail}</small></span>{source.value === 'direct_local' && <Monitor size={20} aria-hidden/>}
  </label>;
  const action = direct ? '使用本机配置' : copying ? '确认复制授权' : '使用此配置';

  if (!active) return null;
  if (install) return <AgentInstallDialog api={api} runtime={base.runtime} name={instanceRuntimeLabel(base)} connected={connected} found={executable?.availability === 'available'} checking={loading} detectionError={readError} reason={executable?.detail} onRecheck={recheckEntry} onClose={() => { setInstall(false); queueMicrotask(() => body.current?.querySelector<HTMLInputElement>('input:checked:not(:disabled)')?.focus()); }}/>;
  return <ContextSurface embedded={embedded} title={`${instance.label} · 配置来源`} subtitle={setupProgress} onClose={onClose} closeDisabled={command.locked} className="native-profile-modal" restoreFocusTo={opener.current}>
    <div ref={body} className="modal-body native-profile-body">
      {navigationError && <p className="notice error" role="alert">{navigationError}</p>}
      <p className="profile-instance-summary">{instanceRuntimeLabel(base)}<span>·</span>{displayInstanceModel(base)}</p>
      {!entryReady && sourceReady && <Notice tone={executable?.availability === 'needs_check' ? 'error' : 'warning'} role="status" title={executable?.availability === 'missing' ? `未检测到 ${instanceRuntimeLabel(base)}` : executable?.availability === 'unsupported' ? 'Agent 启动入口需要调整' : '暂时无法确认 Agent 入口'}>
        <p>{executable?.detail}</p><div className="button-row"><Button size="sm" onClick={openInstall} disabled={!connected || command.locked}>查看安装指引</Button><IconButton size="xs" label="重新检测" icon={<RefreshCw size={14}/>} busy={loading} onClick={recheckEntry} disabled={!connected || loading || command.locked}/></div>
      </Notice>}
      {state?.configured && <p className="profile-current">当前来源：{SOURCES.find(item => item.value === state.selection?.source.kind)?.label ?? '已登记'}</p>}
      <fieldset className="profile-sources direct" aria-label="默认来源" disabled={!sourceReady || command.locked}>{option(DIRECT)}</fieldset>
      {loading && <p className="profile-checking" role="status">正在读取当前配置来源…</p>}
      {readError && <Notice tone="error" role="alert" detail={readError} action={<IconButton size="xs" label="重新读取配置来源" icon={<RefreshCw size={14}/>} busy={loading} onClick={() => setReadAttempt(value => value + 1)} disabled={!connected || loading || command.locked}/>}>配置来源读取失败，请重试。</Notice>}

      <button type="button" className="profile-advanced-toggle" aria-expanded={advanced} aria-controls="profile-other-sources" onClick={() => setAdvanced(value => !value)} disabled={!sourceReady || command.locked}>
        其他配置来源<ChevronDown size={16} aria-hidden/>
      </button>
      {advanced && <div id="profile-other-sources" className="profile-advanced-options">
        <fieldset className="profile-sources" aria-label="隔离来源" disabled={!sourceReady || command.locked}>{ISOLATED.map(option)}</fieldset>
        {copying && <fieldset className="form-fields profile-paths" disabled={command.locked}>
          <label className="field">本机原生目录<input value={sourceRoot} onChange={event => { setSourceRoot(event.target.value); changed(); }} placeholder="需要核查的原生配置目录" spellCheck={false}/></label>
          <label className="field">全局配置文件 <span className="field-hint">可留空</span><input value={globalConfig} onChange={event => { setGlobalConfig(event.target.value); changed(); }} spellCheck={false}/></label>
          <label className="profile-check"><input type="checkbox" checked={includeTools} onChange={event => { setIncludeTools(event.target.checked); changed(); }}/><span>预览中包含 MCP / Skills 配置</span></label>
          <label className="profile-check"><input type="checkbox" checked={wantCredentials} onChange={event => { setWantCredentials(event.target.checked); changed(); }}/><span>预览中包含本机凭据（需另行确认）</span></label>
        </fieldset>}
      </div>}
      {!direct && !advanced && <p className="profile-source-note">已选择：{SOURCES.find(item => item.value === kind)?.label}</p>}

      {copying && <div className="profile-preview-action"><Button onClick={() => void inspect()} busy={inspecting} disabled={!connected || !canInspect || inspecting || command.locked || !sourceRoot.trim()}>预览要复制的文件</Button><span>仅检查路径，不修改文件。</span></div>}
      {!copying && inspecting && <p className="profile-checking" role="status">正在检查{direct ? '本机配置' : '配置来源'}…</p>}
      {previewError && <Notice tone="error" role="alert" detail={previewError} action={<div className="button-row"><IconButton size="xs" label="重新检查" icon={<RefreshCw size={14}/>} busy={inspecting} onClick={() => void inspect()} disabled={!connected || !canInspect || inspecting || command.locked}/><Button size="sm" variant="quiet" onClick={openInstall} disabled={!connected || command.locked}>查看安装指引</Button></div>}>配置来源检查失败，请重试。</Notice>}
      {preview && <section className={`profile-preview ${copying ? 'copy-preview' : ''}`}>
        {!copying && <div className="profile-ready"><CheckCircle2 size={16} aria-hidden/><div><strong>{direct ? '沿用本机配置' : '使用独立环境'}</strong><code>{displayPath(direct ? preview.source_root || '本机原生目录' : preview.private_native_root)}</code></div></div>}
        <p className="profile-mode-summary">{modes.length ? `可用模式：${modes.join('、')}` : '当前没有可用的运行模式'}</p>
        {!modes.length && preview.capabilities.reason && <p className="notice warning">{preview.capabilities.reason}</p>}
        {copying ? <><h3>计划使用的文件</h3><ProfileFiles preview={preview}/>
          <p className="profile-destination">复制到 <code>{displayPath(preview.private_native_root)}</code></p>
          <fieldset className="profile-consents" disabled={command.locked}>
            <label className="profile-check"><input type="checkbox" checked={copyConfiguration} onChange={event => setCopyConfiguration(event.target.checked)}/><span>允许首次启动时复制上述配置文件到 Lab 私有位置</span></label>
            {wantCredentials && <label className="profile-check credential-consent"><input type="checkbox" checked={copyCredentials} onChange={event => setCopyCredentials(event.target.checked)}/><LockKeyhole size={14} aria-hidden/><span>额外允许复制上述本机文件凭据；凭据不会写入工作区</span></label>}
          </fieldset>
        </> : null}
        <details className="profile-technical"><summary>技术详情</summary>
          {sourceReady && <AgentVersionEvidence installed={executable?.availability === 'available' ? [{ version: executable.package_version ?? null, source: 'package_metadata' }] : []}
            installedEmpty={executable?.availability === 'missing' ? '未检测到可执行文件' : executable ? '入口待确认' : '版本未读取'} testedVersions={state?.tested_versions}/>}
          <dl><dt>{direct ? '本机配置目录' : '本机来源'}</dt><dd><code>{preview.source_root ? displayPath(preview.source_root) : '不复制本机文件'}</code></dd><dt>{direct ? 'Lab 辅助位置' : 'Lab 私有位置'}</dt><dd><code>{displayPath(preview.private_native_root)}</code></dd></dl>
          {direct && <p className="choice-help">不复制、不改写本机配置；Lab 创建的原生会话会出现在终端历史中，辅助位置只存放临时工具配置与会话登记。</p>}
          {!direct && !copying && <ProfileFiles preview={preview}/>}
          <p className="choice-help">自动模式：{preview.capabilities.automatic ? '可用' : '不可用'}；精细模式：{preview.capabilities.fine ? '可用' : '不可用'}；只汇总模式：{preview.capabilities.summary_only ? '可用' : '不可用'}。</p>
          {modes.length > 0 && preview.capabilities.reason && <p className="choice-help">{preview.capabilities.reason}</p>}
          {preview.notes.length > 0 && <ul className="profile-notes">{preview.notes.map((note, index) => <li key={index}>{note}</li>)}</ul>}
        </details>
      </section>}
      <section className="native-login-card" aria-label="此实例的原生登录" hidden={!loginReady} inert={!loginReady}><h3>原生登录</h3><NativeLoginTerminal api={api} runtime={base.runtime} projectId={projectId} instanceId={base.instance_id} connected={connected && loginReady} disabled={command.locked || !!command.conflict || !loginReady} revision={JSON.stringify([instance.version, readAttempt, inspectionAttempt])}/></section>
      {!loginReady && sourceReady && <p className="profile-source-note">保存来源后可在此打开登录终端。</p>}
      <div className="profile-channel-link"><span>需要更换本机 API 渠道？</span><Button size="sm" variant="quiet" icon={<KeyRound size={14} aria-hidden/>} onClick={manageChannels} disabled={command.locked}>管理渠道</Button></div>
      <CommandNotice command={command} connected={connected} onReview={review}/>
      {command.error?.code === 'invalid_transition' && <p className="choice-help">当前选择已保留。若原生会话仍在使用此配置，请先关闭它再修改来源。</p>}
    </div>
    <ModalFooter context={!connected ? '连接恢复后可确认' : !entryReady ? '处理入口问题后，重新检测并继续配置' : copying && !prepared ? '先预览文件，再确认复制授权' : copying && !consentsReady ? '请确认上方的文件复制授权' : '只保存来源，不启动 Agent'}>
      <Button onClick={onClose} disabled={command.locked}>返回</Button>
      <Button variant="primary" onClick={save} busy={command.busy} disabled={!canSave}>{command.busy ? '正在保存…' : action}</Button>
    </ModalFooter>
  </ContextSurface>;
}

function ProfileFiles({ preview }: { preview: NativeProfilePreview }) {
  return preview.files.length ? <ul className="profile-files">{preview.files.map((file, index) => <li key={index}><FileText size={16} aria-hidden/><div><strong>{file.category}</strong><code>{displayPath(file.source_path)}</code><span>→ {file.relative_path}</span></div></li>)}</ul> : <p className="choice-help">此来源没有需要复制的本机文件。</p>;
}

import { useEffect, useRef, useState, type ReactNode } from 'react';
import { Check, ChevronDown, Lock, Pencil, Plus, RotateCcw, ShieldCheck, Sparkles, Unlink, UserCheck, Waypoints } from 'lucide-react';
import { newId } from '../api';
import { displayPath } from '../chat/labels';
import AgentAvatar from '../chat/AgentAvatar';
import ModelBrandIcon from '../chat/ModelBrandIcon';
import ModelSelectionField from '../chat/ModelSelectionField';
import { Button, Field, IconButton, InlineLoading, Modal, ModalFooter, Notice, StatusChip } from '../ui';
import { ConfigPath } from './ConfigPath';
import { asConfigError, type AgentConfigApi, type AgentConfigError } from './api';
import { AgentLiveConfig } from './AgentLiveConfig';
import { APPLIED, checkCodeKnown, checkCodeLabel, fieldValue, incompatibility, pairedConfig } from './labels';
import type { AgentModelSourceView } from './magpieAndAccountsApi';
import { MagpieIcon, isMagpieChannel } from './MagpieIcon';
import { QuickConfig } from './QuickConfig';
import type { AppliedView, ChannelView, ChannelWriteReceipt, ConfigRuntime, FieldDiff, NativePreview, NativeWriteReceipt, Preset, RestartInstance, RestartSummary } from './types';
import { useCheckRun } from './usePoll';
import { NATIVE_ABORTED, NATIVE_PENDING, useWrite } from './useWrite';
import { WriteStatus } from './WriteStatus';
import { ErrorNotice } from './ErrorNotice';
import TechnicalDetails from '../chat/TechnicalDetails';

const CHANGE = { add: '新增', change: '修改', remove: '删除' } as const;
// The server hands a write that changed fields to every open Project (docs/architecture/WEB_CONTRACTS.md); running
// instances that read the file then show the conversation's “配置待重启” prompt. This page restarts nothing itself.
export const RESTART_NOTE = '需要重启的实例会在对话中提示“配置待重启”，本页不会重启进程。';
/** A receipt read back after an uncertain response carries no per-instance summary. */
export const RESTART_UNLISTED = '读取此配置的运行中实例会在对话中提示“配置待重启”，本页不会重启进程。';
/** Same sentence as the server's `terminal_hint` (crates/prismlab-web/src/config_restart.rs), so both cases read alike. */
export const TERMINAL_HINT = '本机配置也影响普通终端；请自行结束并重新打开相应 Agent。已运行进程是否重读配置尚待验证。';
const EFFECT = {
  restart_required: { label: '需要重启', tone: 'amber' },
  hot_reload: { label: '自动热重载', tone: 'green' },
  next_start: { label: '下次启动生效', tone: 'blue' },
} as const;
const instanceName = (item: RestartInstance) => `${item.project_name}${item.conversation_name ? ` · ${item.conversation_name}` : ''} · ${item.instance_label}`;

/** Which Lab instances a confirmed write reaches (DESIGN §6.3), and the manual step for ordinary terminals. */
export function RestartOutcome({ agentName, restart }: { agentName: string; restart?: RestartSummary | null }) {
  const restarting = restart?.affected.some(item => item.effect === 'restart_required') ?? false;
  return <Notice tone={restarting ? 'warning' : 'info'} title={restarting ? '相关实例需要重启' : 'Lab 实例'}>
    {restart ? <>
      {restart.affected.length ? <ul className="settings-restart-list" aria-label="受影响的实例">{restart.affected.map(item => { const effect = EFFECT[item.effect ?? 'next_start'];
        return <li key={JSON.stringify([item.project_id, item.conversation_id ?? 'default', item.instance_id])}><span>{instanceName(item)}</span><StatusChip tone={effect.tone}>{effect.label}</StatusChip></li>; })}</ul>
        : <p>已打开的项目中没有直接读取此配置的 {agentName} 实例。</p>}
      {restarting && <p>{RESTART_NOTE}</p>}
      {restart.unaffected.length > 0 && <p className="choice-help">未确认读取此次配置：{restart.unaffected.map(instanceName).join('、')}</p>}
      {restart.unavailable_projects.length > 0 && <p>未能通知：{restart.unavailable_projects.map(item => `${item.project_name}${item.conversation_name ? ` · ${item.conversation_name}` : ''}`).join('、')}。请在相应对话中核对相关实例。</p>}
      <p>{restart.terminal_hint}</p>
    </> : <><p>{RESTART_UNLISTED}</p><p>{TERMINAL_HINT}</p></>}
  </Notice>;
}

/** One side of a field change. Masked values never reach the client, so they read as a lock rather than as text. */
function DiffValue({ side, value }: { side: 'before' | 'after'; value: FieldDiff['before'] }) {
  return <div className={`native-write-line ${side === 'before' ? 'is-before' : 'is-after'}`}>
    <span className="native-write-sign" aria-hidden="true">{side === 'before' ? '−' : '+'}</span>
    <span className="sr-only">{side === 'before' ? '原值：' : '新值：'}</span>
    {value.kind === 'masked' ? <span className="native-write-masked"><Lock size={12} aria-hidden="true"/>已掩码</span> : <code>{fieldValue(value)}</code>}
  </div>;
}

/**
 * Field changes as a per-field unified diff (codex-host DiffBlock): the removed value on a red “−” line, the written
 * value on a green “+” line, and a total per kind above, so what will change is visible without reading columns.
 */
function FieldChanges({ changes }: { changes: FieldDiff[] }) {
  const counts = (['change', 'add', 'remove'] as const).map(kind => [kind, changes.filter(item => item.change === kind).length] as const).filter(([, count]) => count > 0);
  return <section className="native-write-diff" aria-label="字段差异">
    <p className="native-write-counts"><strong>{changes.length} 个字段将改动</strong>{counts.map(([kind, count]) => <span key={kind} className="native-write-count" data-change={kind}>{CHANGE[kind]} {count}</span>)}</p>
    <ol className="native-write-changes">{changes.map(change => <li key={change.path} className="native-write-change" data-change={change.change}>
      <div className="native-write-field"><code className="native-write-path">{change.path}</code><span className="native-write-kind">{CHANGE[change.change]}</span></div>
      {change.before.kind !== 'absent' && <DiffValue side="before" value={change.before}/>}
      {change.after.kind !== 'absent' && <DiffValue side="after" value={change.after}/>}
      {change.before.kind === 'absent' && change.after.kind === 'absent' && <div className="native-write-line"><code>{fieldValue(change.after)}</code></div>}
    </li>)}</ol>
  </section>;
}

type Action = { kind: 'apply'; channel: ChannelView; model?: string } | { kind: 'restore' | 'rollback' };

/**
 * Preview → explicit confirmation → backup and field-level write of one native configuration file.
 * Keeps the field-diff preview and backup guarantee calm and frictionless without a premature client expiry timer;
 * if the server reports a stale preview on confirm, the user can reload and re-preview in place.
 */
export function NativeWriteDialog({ api, runtime, agentName, applied, action, connected, onClose, onDone, onReloaded, onRelease, onFailure, onBusyChange }: {
  api: AgentConfigApi; runtime: ConfigRuntime; agentName: string; applied: AppliedView; action: Action; connected: boolean;
  onClose: () => void; onDone: (receipt: NativeWriteReceipt) => void; onReloaded: () => void; onRelease: () => void; onFailure?: (error: AgentConfigError) => void;
  onBusyChange?: (busy: boolean) => void;
}) {
  const [preview, setPreview] = useState<NativePreview | null>(null); const [loading, setLoading] = useState(true);
  const [previewError, setPreviewError] = useState<AgentConfigError | null>(null);
  const [receipt, setReceipt] = useState<NativeWriteReceipt | null>(null);
  const done = useRef(onDone); done.current = onDone;
  const write = useWrite(api, onFailure);
  useEffect(() => {
    onBusyChange?.(write.locked);
    return () => onBusyChange?.(false);
  }, [write.locked, onBusyChange]);
  // The confirm button is replaced by the outcome: move focus to it so keyboard and screen-reader users land on it.
  const outcome = useRef<HTMLDivElement>(null);
  useEffect(() => { if (receipt) outcome.current?.focus(); }, [receipt]);
  const apply = action.kind === 'apply';
  const rollback = action.kind === 'rollback';
  useEffect(() => { if (write.error?.code === 'native_pending' || write.error?.code === 'native_aborted') onReloaded(); }, [write.error?.code]);
  // The versions are those shown when the dialog opened; only an explicit reload reads newer ones, so a refresh of the
  // page after a successful write never triggers another preview.
  const [versions, setVersions] = useState(() => ({ applied: applied.version, channel: action.kind === 'apply' ? action.channel.version : '' }));
  async function load(fresh = false) {
    setLoading(true); setPreviewError(null); setPreview(null); write.clear();
    try {
      let next = versions;
      if (fresh) {
        const [latestApplied, latestChannels] = await Promise.all([api.applied(runtime), api.channels()]);
        const channel = action.kind === 'apply' ? latestChannels.items.find(item => item.id === action.channel.id) : undefined;
        next = { applied: latestApplied.version, channel: channel?.version ?? versions.channel }; setVersions(next); onReloaded();
      }
      setPreview(await api.preview(runtime, action.kind === 'apply'
        ? { action: 'apply', expected_version: next.applied, channel_id: action.channel.id, channel_version: next.channel, model: action.model }
        : { action: action.kind, expected_version: next.applied }));
    } catch (error) { const next = asConfigError(error); setPreviewError(next); onFailure?.(next); }
    finally { setLoading(false); }
  }
  useEffect(() => { void load(); }, []);
  function confirm() {
    if (!preview || !connected || write.locked || repreview || drift || interrupted) return;
    const body = { command_id: newId('command'), expected_version: preview.expected_version, preview_id: preview.preview_id, confirm_native_write: true as const };
    write.run(body.command_id, client => apply ? client.apply(runtime, body) : rollback ? client.rollback(runtime, body) : client.restore(runtime, body),
      operation => operation.kind === 'native_write' && operation.receipt.command_id === body.command_id ? operation.receipt : null,
      result => { setReceipt(result); done.current(result); });
  }
  const failure = previewError ?? write.error;
  const repreview = !!previewError || !!failure && ['preview_expired', 'preview_stale', 'version_conflict', 'native_aborted'].includes(failure.code);
  const interrupted = failure?.code === 'native_pending';
  const drift = failure?.code === 'config_drift';
  const title = apply ? `应用到 ${agentName}` : rollback ? `撤销 ${agentName} 中断写入` : `恢复 ${agentName} 原配置`;
  return <Modal title={title} onClose={onClose} closeDisabled={write.locked} wide>
    <div className="modal-body settings-native">
      {receipt ? <div ref={outcome} tabIndex={-1} className="settings-focus-target">
        <Notice tone="success" role="status" title={action.kind === 'apply' ? `已写入渠道“${action.channel.name}”` : rollback ? '已撤销中断的写入' : '已恢复原配置'}>
          <p>文件：<code>{displayPath(preview?.target_path ?? applied.target_path)}</code></p>
          <p>{receipt.change ? `已修改 ${receipt.change.changed_fields.length} 个字段${receipt.backup_id ? '，写入前已备份原文件' : ''}。` : '本机文件内容无需修改，已记录当前状态。'}</p>
          {apply && receipt.change && <p>可在“配置详情与恢复”中随时切回原生账号。</p>}
        </Notice>
        {receipt.change && <RestartOutcome agentName={agentName} restart={receipt.restart}/>}
      </div> : loading ? <InlineLoading>正在读取配置变更…</InlineLoading> : preview ? <>
        <div className="native-write-target">
          <div className="native-write-action">{action.kind === 'apply'
            ? <><strong>{action.channel.name}</strong><span className="native-write-version">渠道 v{versions.channel}</span>{(action.model ?? action.channel.default_model) && <span className="native-write-model-wrap"><ModelBrandIcon model={action.model ?? action.channel.default_model} size={13} /><code className="native-write-model">{action.model ?? action.channel.default_model}</code></span>}</>
            : <strong>{rollback ? '恢复到上次写入开始前' : '还原 Lab 写入过的字段的首次原值'}</strong>}</div>
          <div className="native-write-files"><span>写入文件</span><ul>{[preview.target_path, ...(preview.additional_paths ?? [])].map(path => <li key={path}><code>{displayPath(path)}</code></li>)}</ul></div>
        </div>
        {preview.changes.length ? <FieldChanges changes={preview.changes}/> : <p className="native-write-empty">本机文件已与预期一致，没有字段需要修改。</p>}
        <p className="native-write-guarantee"><ShieldCheck size={14} aria-hidden="true"/><span>{apply
          ? '确认后备份并更新这些字段，之后可随时恢复原配置。'
          : rollback ? '若文件在中断后被其他程序修改，撤销会停止。' : '只还原 Lab 写入过的字段；若它们已在 Lab 外修改，恢复会停止。'}</span></p>
        {(preview.warnings.length > 0 || (!apply && runtime === 'codex')) && <ul className="native-write-notes">
          {!apply && runtime === 'codex' && <li>依赖 prismlab 提供方创建的 Codex 会话，恢复原配置后可能无法再续接。</li>}
          {preview.warnings.map(warning => <li key={warning}>{warning}</li>)}
        </ul>}
      </> : null}
      {drift ? <Notice tone="warning" role="alert" title="本机配置已在 Lab 外修改">
        <p>这些字段未被覆盖；请在外部改回后重新预览，或停止管理。</p>
        <div className="button-row settings-inline-actions"><Button size="sm" onClick={() => void load()}>重新预览</Button><Button size="sm" variant="quiet" icon={<Unlink size={14}/>} onClick={onRelease}>停止管理…</Button></div>
      </Notice> : previewError ? <ErrorNotice tone="error" role="alert" summary={previewError.code === 'busy' ? '上次写入尚未完成核对，暂时不能生成新的预览。' : '预览失败，请重试。'} detail={previewError}/>
        : <WriteStatus write={write} summary={write.error?.code === 'native_pending' ? NATIVE_PENDING : write.error?.code === 'native_aborted' ? NATIVE_ABORTED : repreview ? '预览已失效，请重新载入并预览。' : apply ? '写入失败，请重试。' : rollback ? '撤销失败，请重试。' : '恢复失败，请重试。'}/>}
      {repreview && !drift && !receipt && <Button size="sm" className="settings-inline-actions" disabled={!connected || loading} onClick={() => void load(true)}>重新载入并预览</Button>}
    </div>
    <ModalFooter>
      {receipt ? <Button variant="primary" onClick={onClose}>完成</Button> : <>
        <Button variant="secondary" onClick={onClose} disabled={write.locked}>取消</Button>
        <Button variant="primary" icon={apply ? <ShieldCheck size={14}/> : <RotateCcw size={14}/>} busy={write.busy} disabled={!preview || !connected || write.locked || repreview || drift || interrupted} onClick={confirm}>{apply ? '备份并应用' : rollback ? '确认撤销' : '恢复原配置'}</Button>
      </>}
    </ModalFooter>
  </Modal>;
}

/** Stop managing the fields: no native file is read or written; restoring is no longer possible afterwards. */
export function ReleaseDialog({ api, runtime, agentName, applied, connected, onClose, onDone, onFailure, onBusyChange }: {
  api: AgentConfigApi; runtime: ConfigRuntime; agentName: string; applied: AppliedView; connected: boolean;
  onClose: () => void; onDone: (receipt: NativeWriteReceipt) => void; onFailure?: (error: AgentConfigError) => void;
  onBusyChange?: (busy: boolean) => void;
}) {
  const write = useWrite(api, onFailure);
  useEffect(() => {
    onBusyChange?.(write.locked);
    return () => onBusyChange?.(false);
  }, [write.locked, onBusyChange]);
  const done = useRef(onDone); done.current = onDone;
  function release() {
    if (!connected || write.locked) return;
    const body = { command_id: newId('command'), expected_version: applied.version, confirm_release: true as const };
    write.run(body.command_id, client => client.release(runtime, body), operation => operation.kind === 'native_write' && operation.receipt.command_id === body.command_id ? operation.receipt : null, receipt => done.current(receipt));
  }
  return <Modal title={`停止由 Lab 管理 ${agentName} 的渠道字段`} onClose={onClose} closeDisabled={write.locked}>
    <div className="modal-body">
      <p>不会读取或修改 <code>{displayPath(applied.target_path)}</code>；之后不能再用“恢复原配置”还原，原值备份仍保留在私有目录。</p>
      <WriteStatus write={write} summary="停止管理失败，请重试。"/>
    </div>
    <ModalFooter><Button variant="secondary" onClick={onClose} disabled={write.locked}>取消</Button><Button variant="danger" busy={write.busy} disabled={!connected || write.locked} onClick={release}>确认停止管理</Button></ModalFooter>
  </Modal>;
}

/**
 * One native configuration target (a catalog Agent with a config writer): mutually exclusive 模型来源
 * 2-way selector (AI 提供商账户 / API 渠道), live config & model inspector, and restore/release/drift actions.
 */
export function WriterCard({
  api,
  runtime,
  agentName,
  applied,
  channels,
  presets = [],
  connected,
  visible = true,
  refreshNonce = 0,
  modelSource,
  nativeAccountContent,
  onChanged,
  onAppliedChannel,
  onChannelSaved,
  onFailure,
  onWriteBusyChange,
  requestedChannel,
  onEditChannel,
  onCreateChannel,
}: {
  api: AgentConfigApi;
  runtime: ConfigRuntime;
  agentName: string;
  applied?: AppliedView;
  channels: ChannelView[];
  presets?: Preset[];
  connected: boolean;
  visible?: boolean;
  refreshNonce?: number;
  modelSource?: AgentModelSourceView | null;
  nativeAccountContent?: ReactNode;
  onChanged: () => void;
  onAppliedChannel?: () => void;
  onChannelSaved?: (receipt: ChannelWriteReceipt) => void;
  onFailure?: (error: AgentConfigError) => void;
  onWriteBusyChange?: (busy: boolean) => void;
  requestedChannel?: ChannelView | null;
  onEditChannel?: (channel: ChannelView) => void;
  onCreateChannel?: () => void;
}) {
  const appliedChannel = channels.find(channel => channel.id === applied?.channel_id);
  const releasedChannel = applied?.released_channel_id ? channels.find(channel => channel.id === applied.released_channel_id) : undefined;
  const defaultChannel = appliedChannel ?? channels.find(channel => !incompatibility(runtime, { ...channel, default_model: channel.default_model ?? channel.models[0]?.id ?? null })) ?? channels[0];
  const [selected, setSelected] = useState(() => requestedChannel?.id ?? defaultChannel?.id ?? '');
  const [sourceChoice, setSourceChoice] = useState<'local' | 'channel' | null>(null);
  const [modelChoice, setModelChoice] = useState<{ channel: string; model: string } | null>(null);
  const [quickConfigOpen, setQuickConfigOpen] = useState(false);
  const [quickConfigLocked, setQuickConfigLocked] = useState(false);
  const [dialogBusy, setDialogBusy] = useState(false);
  const [liveRefreshNonce, setLiveRefreshNonce] = useState(0);
  const combinedWriteBusy = dialogBusy || quickConfigLocked;
  useEffect(() => {
    onWriteBusyChange?.(combinedWriteBusy);
    return () => onWriteBusyChange?.(false);
  }, [combinedWriteBusy, onWriteBusyChange]);
  useEffect(() => { if (requestedChannel) { setSelected(requestedChannel.id); setSourceChoice('channel'); setModelChoice(null); } }, [requestedChannel]);
  useEffect(() => { if (!selected && !requestedChannel && defaultChannel) setSelected(defaultChannel.id); }, [selected, requestedChannel, defaultChannel]);
  const [dialog, setDialog] = useState<Action | 'release' | null>(null);
  const card = useRef<HTMLElement>(null); const focusAfterDialog = useRef(false);
  useEffect(() => {
    if (!dialog && focusAfterDialog.current) {
      (card.current?.querySelector<HTMLSelectElement>('select:not(:disabled)') ?? card.current)?.focus(); focusAfterDialog.current = false;
    }
  }, [dialog]);
  const drift = useCheckRun(api, onFailure);
  if (!applied) return <article data-runtime={runtime} className="settings-writer"><Notice tone="warning" title={`${agentName} 配置暂不可读`} compact><Button size="sm" disabled={!connected} onClick={onChanged}>重新读取</Button></Notice></article>;
  const status = APPLIED[applied.status] ?? APPLIED.unmanaged; const managed = applied.status === 'managed';
  const activeFromMagpie = modelSource?.source === 'magpie' || Boolean(managed && appliedChannel && isMagpieChannel(appliedChannel));
  const activeFromCustomApi = !managed && !activeFromMagpie && (
    modelSource?.source === 'custom_api'
    || (modelSource?.mode === 'api_channel' && !modelSource.channel_id)
  );
  const activeFromExternalApi = !managed && (activeFromMagpie || activeFromCustomApi);
  const source = sourceChoice ?? (managed || requestedChannel || activeFromMagpie || activeFromCustomApi ? 'channel' : 'local');
  // Keep the initial suggestion stable when the refreshed list reorders; missing selections need a new choice.
  const choice = selected ? channels.find(channel => channel.id === selected) : defaultChannel;
  const missingChoice = !!selected && !choice;
  const models = choice ? [...choice.models] : [];
  if (choice?.default_model && !models.some(model => model.id === choice.default_model)) models.push({ id: choice.default_model, label: null, origin: 'manual', observed_at: null });
  const currentModelId = runtime === 'droid' ? applied.current?.model?.replace(/^custom:prismlab\//, '') : runtime === 'opencode' || runtime === 'copilot' || runtime === 'grok-build' ? applied.current?.model?.replace(/^prismlab\//, '') : applied.current?.model;
  const currentModel = managed && choice?.id === applied.channel_id
    ? models.find(model => model.id === currentModelId)?.id : undefined;
  const model = modelChoice && modelChoice.channel === choice?.id ? modelChoice.model : currentModel ?? choice?.default_model ?? models[0]?.id ?? '';
  const blocked = choice ? !models.length ? '请先为渠道添加模型。' : !models.some(item => item.id === model) ? '所选模型已移除，请重新选择。' : incompatibility(runtime, { ...choice, default_model: model }) : missingChoice ? '所选渠道已不存在，请重新选择。' : '请先新建渠道或接入本机 Magpie。';
  const outdated = managed && appliedChannel && applied.channel_version !== appliedChannel.version;
  const driftCondition = drift.view?.local_conditions.find(item => item.code === 'native_configuration_and_drift');
  // While a check is in flight the button stays focusable (aria-disabled) so keyboard focus is not dropped to the page.
  const checking = drift.write.locked || drift.view?.state === 'sending';
  function checkDrift() {
    if (!appliedChannel || checking) return;
    drift.reset();
    drift.start({ expected_version: appliedChannel.version, request: { channel_id: appliedChannel.id, channel_version: appliedChannel.version, kind: 'local_conditions', runtime, source: 'direct_local', model: null }, preview_id: null, confirm_network: false, confirm_possible_charge: false });
  }
  function finished() {
    if (dialog === 'release' || dialog?.kind === 'restore') focusAfterDialog.current = true;
    if (dialog && dialog !== 'release' && dialog.kind === 'apply') onAppliedChannel?.();
    onChanged(); drift.reset(); setLiveRefreshNonce(value => value + 1);
  }
  const driftCode = drift.view?.code ?? 'outcome_unknown';
  const driftResult: { tone: 'success' | 'warning'; text: string; code?: string } | null = !drift.view || drift.view.state === 'sending' ? null
    : driftCondition?.status === 'passed' ? { tone: 'success', text: '本机配置与工作台记录一致。' }
    : drift.view.code === 'config_drift' ? { tone: 'warning', text: '本机配置已被外部修改，请改回或停止管理。' }
    : driftCondition?.status === 'unknown' ? { tone: 'warning', text: '配置正在更新，暂时无法核对，请稍后重试。' }
    : { tone: 'warning', text: checkCodeLabel(driftCode), code: checkCodeKnown(driftCode) ? undefined : driftCode };
  return <article ref={card} tabIndex={-1} data-runtime={runtime} className="settings-writer settings-focus-target" aria-label={`${agentName} 渠道`}>
    <header>
      <AgentAvatar runtime={runtime} className="settings-runtime-avatar"/>
      <div className="settings-writer-identity">
        <div>
          <h3>{agentName}</h3>
          <div className="settings-writer-chips">
            {activeFromMagpie && (
              <StatusChip tone="green" dot>
                <MagpieIcon size={12} />
                <span>本机 Magpie</span>
              </StatusChip>
            )}
            {managed && <StatusChip tone="teal">API 渠道</StatusChip>}
            {activeFromCustomApi && <StatusChip tone="teal">自定义 API</StatusChip>}
            {!managed && !activeFromMagpie && !activeFromCustomApi && <StatusChip tone="neutral">原生账号</StatusChip>}
          </div>
        </div>
        <p>
          {managed
            ? appliedChannel?.name ?? modelSource?.channel_name ?? '已应用 API 渠道'
            : activeFromMagpie
              ? [modelSource?.channel_name ?? '本机 Magpie 网关', modelSource?.base_url].filter(Boolean).join(' · ')
              : activeFromCustomApi
                ? ['自定义 API', modelSource?.base_url ?? applied.current?.base_host].filter(Boolean).join(' · ')
                : applied.current?.state === 'read'
                  ? [applied.current.provider, applied.current.base_host].filter(Boolean).join(' · ') || '沿用 Agent 原生登录与配置'
                  : applied.current?.state === 'absent'
                    ? '使用 Agent 默认设置'
                    : '沿用 Agent 原生登录与配置'}
          {(applied.current?.model ?? modelSource?.default_model) && <> · <span className="settings-writer-model-inline"><ModelBrandIcon model={applied.current?.model ?? modelSource?.default_model} size={13} /><span className="mono">{applied.current?.model ?? modelSource?.default_model}</span></span></>}
        </p>
      </div>
    </header>
    {applied.current?.state === 'unreadable' && <Notice tone="warning" compact>本机配置暂时无法读取，请检查文件格式或权限后刷新。</Notice>}
    {outdated && <Notice tone="warning" compact>渠道有更新，重新应用后生效。</Notice>}
    {applied.pending_write && <Notice tone="warning" compact>{pairedConfig(runtime) ? <><p>上次写入尚未完成核对。</p><Button size="sm" disabled={!connected} onClick={() => setDialog({ kind: 'rollback' })}>预览撤销</Button></> : <p>上次写入尚未完成核对，请勿手动修改该文件。</p>}</Notice>}

    <div className="settings-source-row settings-model-source-picker">
      <div className="settings-model-source-head">
        <span>模型来源</span>
        <small>同一 Agent 在原生提供商账户与 API 渠道之间二选一。</small>
      </div>
      <div className="settings-source-options" role="group" aria-label={`${agentName} 模型来源`}>
        <button type="button" aria-pressed={source === 'local'} onClick={() => setSourceChoice('local')}>
          <UserCheck size={14} aria-hidden="true"/>
          <span>使用 AI 提供商账户（原生登录）</span>
          {source === 'local' && <Check size={14} aria-hidden="true"/>}
        </button>
        <button type="button" aria-pressed={source === 'channel'} onClick={() => setSourceChoice('channel')}>
          <Waypoints size={14} aria-hidden="true"/>
          <span>使用 API 渠道</span>
          {source === 'channel' && <Check size={14} aria-hidden="true"/>}
        </button>
      </div>
    </div>

    {source === 'local' ? <div className="settings-local-source">
      {managed ? (
        <div className="settings-restore-native-banner">
          <p>当前本机配置正由 API 渠道 <strong>{appliedChannel?.name ?? '工作台渠道'}</strong> 接管。恢复后将还原 Lab 写入前的原生配置。</p>
          <Button variant="primary" size="sm" icon={<RotateCcw size={14}/>} disabled={!connected || applied.pending_write} onClick={() => setDialog({ kind: 'restore' })}>
            切回原生账号（恢复配置）
          </Button>
        </div>
      ) : activeFromExternalApi ? (
        <Notice tone="info" compact>
          {activeFromMagpie
            ? '当前本机配置正通过本机 Magpie 网关提供模型，尚未启用官方订阅账户；如需改回官方订阅登录，请先在 Magpie 或本机配置文件中解除网关接管。'
            : '当前本机配置正通过自定义 API 提供模型，尚未启用官方订阅账户；如需改回官方订阅登录，请先清理本机配置文件中的自定义端点或 API 密钥。'}
        </Notice>
      ) : (
        <p>{applied.current?.state === 'absent' ? '尚无配置文件，使用 Agent 的默认设置与原生登录。' : '使用本机已有的登录、模型与工具设置。'}</p>
      )}
      {nativeAccountContent}
    </div> : <div className="settings-writer-selection">
      {activeFromExternalApi && (
        <Notice tone="info" compact>
          {activeFromMagpie
            ? `当前本机配置已由本机 Magpie 网关接管${modelSource?.base_url ? `（${modelSource.base_url}）` : ''}，未使用官方订阅账户；如需改用其他工作台渠道，可在下方选择并预览应用。`
            : `当前本机配置已使用自定义 API${modelSource?.base_url ? `（${modelSource.base_url}）` : ''}，未使用官方订阅账户；如需改由工作台统一管理，可在下方选择或新建渠道并预览应用。`}
        </Notice>
      )}
      <div className="settings-writer-channel-heading">
        <span>选择 API 渠道与默认模型</span>
        <div className="settings-writer-channel-actions">
          <Button size="sm" variant="quiet" icon={<Sparkles size={14}/>} disabled={!connected} onClick={() => setQuickConfigOpen(true)}>快捷配置</Button>
          {onCreateChannel && <Button size="sm" variant="quiet" icon={<Plus size={14}/>} disabled={!connected} onClick={onCreateChannel}>新建渠道</Button>}
        </div>
      </div>
      <div className="settings-writer-fields">
        <Field label="选择渠道" className="settings-channel-select">
          <select className="select" value={choice?.id ?? (missingChoice ? selected : '')} onChange={event => { setSelected(event.target.value); setModelChoice(null); }} disabled={!channels.length}>
            {missingChoice && <option value={selected}>所选渠道已不存在，请重新选择</option>}
            {!channels.length && <option value="">暂无渠道</option>}
            {channels.map(channel => { const reason = incompatibility(runtime, { ...channel, default_model: channel.default_model ?? channel.models[0]?.id ?? null }); return <option key={channel.id} value={channel.id}>{channel.name}{reason ? '（需调整）' : ''}</option>; })}
          </select>
        </Field>
        <ModelSelectionField key={choice?.id ?? 'no-channel'} mode="list" runtime={runtime} label="默认模型" value={model ?? ''} choices={models.map(item => item.id)} choiceLabels={Object.fromEntries(models.map(item => [item.id, `${item.label ?? item.id}${item.id === choice?.default_model ? ' · 渠道默认' : ''}`]))} disabled={!models.length} onChange={model => choice && setModelChoice({ channel: choice.id, model })}/>
      </div>
      {blocked && <div className="settings-blocked"><p className="choice-help">{blocked}</p>{choice && onEditChannel && <IconButton size="sm" label="编辑所选渠道" icon={<Pencil size={16}/>} disabled={!connected} onClick={() => onEditChannel(choice)}/>}</div>}
      <div className="settings-writer-submit"><Button variant="primary" disabled={!connected || !choice || !!blocked || applied.pending_write} onClick={() => choice && model && setDialog({ kind: 'apply', channel: choice, model })}>预览应用</Button></div>
    </div>}

    <AgentLiveConfig
      api={api}
      runtime={runtime}
      displayName={agentName}
      configWriter={runtime}
      applied={applied}
      channels={channels}
      modelSource={modelSource}
      connected={connected}
      visible={visible}
      onOpenQuickConfig={() => setQuickConfigOpen(true)}
      onFailure={onFailure}
      refreshNonce={liveRefreshNonce + refreshNonce}
    />

    <details className="settings-writer-details"><summary><span>配置详情与恢复</span><span className="native-write-backup-state">{managed && <span>已备份原值，可恢复</span>}<ChevronDown size={14}/></span></summary>
      <dl className="settings-facts">
        <div><dt>配置文件</dt><dd><ConfigPath path={applied.target_path}/></dd></div>
        <div><dt>管理状态</dt><dd>{status.label}{managed && ` · 渠道 v${applied.channel_version}`}</dd></div>
        {applied.status === 'released' && applied.released_channel_id && <div><dt>最后应用</dt><dd>{releasedChannel?.name ?? applied.released_channel_id}</dd></div>}
      </dl>
      {pairedConfig(runtime) && <p className="choice-help">{runtime === 'dsh' ? '密钥凭据另写入 .credentials.yaml。' : `${runtime === 'copilot' ? '提供方与模型' : '模型连接'}另写入 ${runtime === 'copilot' ? 'providers.json' : 'models.json'}。`}</p>}
      {managed && <div className="button-row settings-writer-actions">
        <Button size="sm" icon={<RotateCcw size={14}/>} disabled={!connected || applied.pending_write} onClick={() => setDialog({ kind: 'restore' })}>恢复原配置</Button>
        <Button size="sm" busy={drift.write.busy || drift.view?.state === 'sending'} disabled={!connected || !appliedChannel} aria-disabled={checking || undefined} onClick={checkDrift}>检查外部修改</Button>
        <Button size="sm" variant="quiet" icon={<Unlink size={14}/>} disabled={!connected || applied.pending_write} onClick={() => setDialog('release')}>停止管理</Button>
      </div>}
    </details>
    {driftResult && <Notice tone={driftResult.tone} compact role="status">{driftResult.text}{driftResult.code && <TechnicalDetails label="详情" values={{ 结果代码: driftResult.code }}/>}</Notice>}
    {drift.view?.state === 'sending' && drift.stalled && <Notice tone="warning" compact>检查仍在进行。<Button size="sm" variant="quiet" onClick={() => void drift.refresh()}>刷新状态</Button></Notice>}
    <WriteStatus write={drift.write} retry={false} summary="检查没有开始，请重试。"/>
    {quickConfigOpen && (
      <Modal
        title={`配置 ${agentName} 接口与模型`}
        subtitle="配置接口地址、API 密钥与默认模型，预览变更后再安全写入本机配置。"
        className="quick-config-modal"
        wide
        closeDisabled={quickConfigLocked}
        onClose={() => {
          setQuickConfigOpen(false);
          setQuickConfigLocked(false);
        }}
      >
        <QuickConfig
          inModal
          api={api}
          runtime={runtime}
          agentName={agentName}
          applied={applied}
          channels={channels}
          presets={presets}
          connected={connected}
          onLockChange={setQuickConfigLocked}
          onClose={() => {
            setQuickConfigOpen(false);
            setQuickConfigLocked(false);
          }}
          onChannelSaved={receipt => {
            onChannelSaved?.(receipt);
            setSelected(receipt.channel.id);
            setSourceChoice('channel');
            setModelChoice(null);
            setLiveRefreshNonce(value => value + 1);
          }}
          onApplied={() => {
            onAppliedChannel?.();
            onChanged();
            setLiveRefreshNonce(value => value + 1);
          }}
          onFailure={onFailure}
        />
      </Modal>
    )}
    {dialog === 'release' ? <ReleaseDialog api={api} runtime={runtime} agentName={agentName} applied={applied} connected={connected} onBusyChange={setDialogBusy} onClose={() => setDialog(null)} onDone={() => { setDialog(null); finished(); }} onFailure={onFailure}/>
      : dialog && <NativeWriteDialog api={api} runtime={runtime} agentName={agentName} applied={applied} action={dialog} connected={connected} onBusyChange={setDialogBusy} onClose={() => setDialog(null)} onDone={finished} onReloaded={onChanged} onRelease={() => { focusAfterDialog.current = true; setDialog('release'); }} onFailure={onFailure}/>}
  </article>;
}

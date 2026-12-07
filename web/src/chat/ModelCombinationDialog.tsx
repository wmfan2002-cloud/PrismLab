import { useEffect, useRef, useState } from 'react';
import { ArrowRight, RefreshCw } from 'lucide-react';
import { ApiError, asApiError, type ApiClient } from '../api';
import { Button, InlineLoading, Modal, ModalFooter, Notice, errorDetail } from '../ui';
import type { AgentConfigApi } from '../settings/api';
import { incompatibility } from '../settings/labels';
import { NativeWriteDialog, RestartOutcome } from '../settings/NativeWrite';
import type { AppliedView, ChannelView, ConfigRuntime, NativeWriteReceipt } from '../settings/types';
import CommandNotice from './CommandNotice';
import type { AgentInstance } from './types';
import { channelSource, sourceChannel } from './modelChannels';
import { modelCombination, modelCombinationEffort, modelEffortLabel, shortModelName, type ModelCombination } from './modelPreferences';
import { useLatest, type CommandState } from './useCommand';
import { isNativeRuntime } from './labels';
import { modelDefault } from './runtimeModel';

type Prepared = { channel: ChannelView; applied: AppliedView; model?: string };
export type ModelCombinationProgress = { prepared: Prepared; receipt: NativeWriteReceipt; writtenSource: ModelCombination['source'] | null };
type Failure = { summary: string; detail?: string };
/** The conflicts thrown below are Lab's own sentences; any other failure shows a fixed sentence with the raw text as detail. */
const OWN_CONFLICTS = new Set(['source_changed', 'channel_changed']);
const failureText = (caught: unknown, summary: string): Failure => caught instanceof ApiError && OWN_CONFLICTS.has(caught.code) ? { summary: caught.message } : { summary, detail: errorDetail(caught) };

/** Native fields and the instance model are separate writes. Keep a successful first step visible until the second is settled. */
export default function ModelCombinationDialog({ api, configApi, projectId, instance, runtime, selection, progress, connected, command, onClose, onApply, onModelOnly, onReview, onFailure }: {
  api: ApiClient; configApi: AgentConfigApi; projectId: string; instance: AgentInstance; runtime: ConfigRuntime; selection: ModelCombination; connected: boolean;
  progress?: ModelCombinationProgress; command: CommandState; onClose: (progress?: ModelCombinationProgress) => void; onApply: (item: ModelCombination) => void; onModelOnly: () => void; onReview: () => Promise<void>; onFailure: (error: ApiError) => void;
}) {
  const [stage, setStage] = useState<'prepare' | 'native' | 'model'>(progress ? 'model' : 'prepare');
  const [prepared, setPrepared] = useState<Prepared | null>(progress?.prepared ?? null); const [loading, setLoading] = useState(false); const [error, setError] = useState<Failure | null>(null); const [blocked, setBlocked] = useState('');
  const [receipt, setReceipt] = useState<NativeWriteReceipt | null>(progress?.receipt ?? null); const [writtenSource, setWrittenSource] = useState<ModelCombination['source'] | null>(progress?.writtenSource ?? null);
  const [revision, setRevision] = useState(0); const alive = useRef(true); const failure = useLatest(onFailure);
  const [releaseRequired, setReleaseRequired] = useState(false);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  const reference = sourceChannel(selection.source);
  const selectedLabel = selection.channelModel ?? selection.model;
  function close() { if (!command.locked && !loading) onClose(receipt && prepared ? { prepared, receipt, writtenSource } : undefined); }
  useEffect(() => {
    if (!connected || stage !== 'prepare' || releaseRequired) return;
    let valid = true; setLoading(true); setError(null); setBlocked(''); setPrepared(null);
    async function load() {
      try {
        if (isNativeRuntime(runtime)) {
          const profile = await api.nativeProfile(projectId, instance.instance_id);
          if (!valid) return;
          if (profile.selection && (profile.selection.runtime !== runtime || profile.selection.source.kind !== 'direct_local')) {
            setBlocked('此实例使用独立配置，请在更多设置中切换为本机配置后再用此渠道。'); return;
          }
        }
        const channels = await configApi.channels(); if (!valid) return;
        const channel = channels.items.find(item => item.id === reference?.id);
        if (!channel) { setBlocked('这个组合的渠道已不存在，可以仅使用模型或返回选择其他渠道。'); return; }
        const model = selection.channelModel ?? (runtime === 'kimi' && selection.model === 'prismlab' ? channel.default_model : runtime === 'droid' ? selection.model?.replace(/^custom:prismlab\//, '') : (runtime === 'opencode' || runtime === 'pi' || runtime === 'copilot' || runtime === 'grok-build' || runtime === 'dsh') ? selection.model?.replace(/^prismlab\//, '') : selection.model) ?? channel.default_model;
        if (!model || (!channel.models.some(item => item.id === model) && channel.default_model !== model)) { setBlocked('此模型已不在渠道中，请返回选择当前可用的模型。'); return; }
        const reason = incompatibility(runtime, { ...channel, default_model: model }); if (reason) { setBlocked(reason); return; }
        const applied = await configApi.applied(runtime); if (!valid) return;
        setPrepared({ channel, applied, model });
        setStage('native');
      } catch (caught) { if (valid) { const next = asApiError(caught); setError(failureText(caught, '核对实例来源与渠道失败，请重试。')); if (next.status === 401 || next.status === 403) failure.current(next); } }
      finally { if (valid) setLoading(false); }
    }
    void load(); return () => { valid = false; };
  }, [api, configApi, projectId, instance.instance_id, runtime, connected, revision, stage, releaseRequired, failure]);

  async function readWrittenState(result: NativeWriteReceipt) {
    setLoading(true); setError(null); setWrittenSource(null);
    try {
      const [applied, profile] = await Promise.all([configApi.applied(runtime), isNativeRuntime(runtime) ? api.nativeProfile(projectId, instance.instance_id) : Promise.resolve(null)]); if (!alive.current) return;
      if (profile?.selection && (profile.selection.runtime !== runtime || profile.selection.source.kind !== 'direct_local')) throw new ApiError('source_changed', '实例配置来源已变化，渠道已保存，请返回重新选择模型。', 409);
      if (applied.version !== result.applied_version || applied.status !== 'managed' || applied.channel_id !== reference?.id || !applied.channel_version) throw new ApiError('channel_changed', '渠道配置在写入后又有变化，模型没有保存，请返回重新核对。', 409);
      const written = channelSource({ id: applied.channel_id, version: applied.channel_version, name: prepared?.channel.name ?? selection.source.label }, 'written');
      setWrittenSource(written);
      onApply(modelCombination(instance, selection.model, written, modelCombinationEffort(selection), selection.channelModel));
    } catch (caught) { if (alive.current) { const next = asApiError(caught); setError(failureText(caught, '核对已写入渠道失败，请重试。')); if (next.status === 401 || next.status === 403) failure.current(next); } }
    finally { if (alive.current) setLoading(false); }
  }
  function nativeDone(result: NativeWriteReceipt) { setReceipt(result); setStage('model'); void readWrittenState(result); }
  async function checkForModelSave() {
    if (!receipt || !writtenSource || loading || command.locked || !connected) return;
    setLoading(true); setError(null);
    try {
      // The source may change while the user reads the write receipt. Never claim the channel reached a private profile.
      const [profile, applied] = await Promise.all([isNativeRuntime(runtime) ? api.nativeProfile(projectId, instance.instance_id) : Promise.resolve(null), configApi.applied(runtime)]);
      if (!alive.current) return;
      if (profile?.selection && (profile.selection.runtime !== runtime || profile.selection.source.kind !== 'direct_local')) throw new ApiError('source_changed', '实例配置来源已变化，渠道已写入本机，模型没有保存，请返回重新核对。', 409);
      if (applied.version !== receipt.applied_version || applied.channel_id !== reference?.id || applied.channel_version !== writtenSource.channelVersion) throw new ApiError('channel_changed', '本机渠道在确认后又有变化，模型没有保存，请返回重新核对。', 409);
      onApply(modelCombination(instance, selection.model, writtenSource, modelCombinationEffort(selection), selection.channelModel));
    } catch (caught) { if (alive.current) { const next = asApiError(caught); setError(failureText(caught, '核对已写入渠道失败，请重试。')); failure.current(next); } }
    finally { if (alive.current) setLoading(false); }
  }
  if (stage === 'native' && prepared) return <NativeWriteDialog api={configApi} runtime={runtime} agentName={instance.label} applied={prepared.applied} action={{ kind: 'apply', channel: prepared.channel, model: prepared.model }} connected={connected}
    onClose={close} onDone={nativeDone} onReloaded={() => undefined} onRelease={() => { setReleaseRequired(true); setStage('prepare'); setBlocked('请在渠道设置中核对漂移或停止管理，再返回使用此组合。'); }} onFailure={onFailure}/>;
  return <Modal title={stage === 'model' ? '完成模型组合配置' : '使用模型组合'} onClose={close} closeDisabled={command.locked || loading} className="model-combination-dialog">
    <div className="modal-body">
      <dl className="model-combination-summary"><div><dt>实例</dt><dd>{instance.label}</dd></div><div><dt>模型</dt><dd title={selectedLabel ?? instance.configured_model ?? undefined}>{selectedLabel ? shortModelName(selectedLabel) : modelDefault(instance.runtime, instance.configured_model)}{selectedLabel?.includes('/') && <small>{selectedLabel}</small>}</dd></div><div><dt>渠道</dt><dd>{prepared?.channel.name ?? selection.source.label}{reference?.version && <small>所选版本 v{reference.version}</small>}</dd></div><div><dt>思考深度</dt><dd>{modelEffortLabel(modelCombinationEffort(selection))}</dd></div></dl>
      {stage === 'prepare' && <><p className="choice-help">渠道切换会影响普通终端和直接沿用此配置的其他实例。</p>{prepared && reference?.version && prepared.channel.version !== reference.version && <Notice tone="warning">渠道已更新到 v{prepared.channel.version}，所选模型仍为 {selectedLabel ?? modelDefault(instance.runtime, instance.configured_model)}。</Notice>}</>}
      {receipt && <><Notice tone="success" title={`渠道“${prepared?.channel.name ?? selection.source.label}”已写入`}><p>{receipt.backup_id ? '原配置已备份，' : '本机字段无需修改，'}模型配置尚未保存。</p></Notice>{receipt.change && <RestartOutcome agentName={instance.label} restart={receipt.restart}/>}</>}
      {loading && <InlineLoading>{stage === 'prepare' ? '正在核对实例来源与渠道…' : '正在核对已写入渠道…'}</InlineLoading>}
      {blocked && <Notice tone="warning">{blocked}</Notice>}
      {error && <Notice tone="error" role="alert" detail={error.detail}>{error.summary}<Button size="sm" icon={<RefreshCw size={14}/>} disabled={!connected || loading || command.locked} onClick={() => receipt ? void readWrittenState(receipt) : setRevision(value => value + 1)}>重新核对</Button></Notice>}
      <CommandNotice command={command} connected={connected} onReview={onReview}/>
    </div>
    <ModalFooter>{stage === 'prepare' ? <><Button disabled={loading || command.locked} onClick={close}>返回模型列表</Button><Button disabled={!connected || loading || command.locked} onClick={onModelOnly}>仅使用模型</Button><Button variant="primary" icon={<ArrowRight size={14}/>} disabled={!connected || loading || !prepared || !!blocked || !!error} onClick={() => setStage('native')}>预览渠道配置</Button></>
      : <><Button disabled={loading || command.locked} onClick={close}>稍后保存模型</Button><Button variant="primary" busy={command.busy} disabled={!connected || loading || command.locked || command.conflict || !writtenSource || !!error} onClick={() => void checkForModelSave()}>保存并完成</Button></>}</ModalFooter>
  </Modal>;
}

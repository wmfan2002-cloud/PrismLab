import { useEffect, useRef, useState } from 'react';
import { ArrowLeft, ArrowUpRight, History, PencilLine, Pin, RefreshCw, Share2 } from 'lucide-react';
import { ApiClient, ApiError, asApiError, newId } from '../api';
import { Button, IconButton, InlineLoading, Modal, ModalFooter, Notice, Tag } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import CommandNotice from '../chat/CommandNotice';
import { useCommand, useLatest } from '../chat/useCommand';
import type { AgentInstance, WorkerCard } from '../chat/types';
import TaskIdentity from '../chat/TaskIdentity';
import TechnicalDetails from '../chat/TechnicalDetails';
import MaterialPreview from './MaterialPreview';
import MaterialCommentsPanel, { type MaterialCommentRequest } from './MaterialCommentsPanel';
import type { MaterialCommentExcerpt } from '../evidence/MaterialExcerpt';
import MaterialReader from './MaterialReader';
import MaterialReferences from './MaterialReferences';
import SharedMaterialSource from './SharedMaterialSource';
import ProjectConventionControls from './ProjectConventionControls';
import ExperimentLedgerPanel from './ExperimentLedgerPanel';
import { isManagedExperimentLedger } from './ExperimentLedgerTypes';
import { useProjectConventions, type ProjectConventionState } from './useProjectConventions';
import { MaterialGlyph } from './MaterialRow';
import { KIND_LABEL, formatMaterialTime, isProjectConvention, materialAuthor, materialCategoryLabel, materialKey, materialRef } from './presentation';
import type { MaterialPage, MaterialRef, MaterialView } from './types';

export default function MaterialDetail({ api, projectId, target, materials, instances = [], workers = [], conventions: suppliedConventions, connected, onBack, onEdit, onOpenMaterial, onOpenRun, onPin, onFailure, onLockedChange, onLedgerSaved, hasMore, loadingMore, onLoadMore, focusThreadId, focusThreadRequest }: {
  api: ApiClient; projectId: string; target: MaterialRef; materials: MaterialView[]; instances?: AgentInstance[]; workers?: WorkerCard[]; connected: boolean;
  onBack: () => void; onEdit: (value: MaterialView) => void; onOpenMaterial: (value: MaterialRef) => void;
  onOpenRun?: (taskId: string, runId: string) => void; onPin?: (ref: MaterialRef) => void; onFailure: (error: ApiError) => void; onLockedChange?: (locked: boolean) => void;
  conventions?: ProjectConventionState;
  hasMore?: boolean; loadingMore?: boolean; onLoadMore?: () => void;
  onLedgerSaved?: (value: MaterialView) => void;
  focusThreadId?: string | null; focusThreadRequest?: number;
}) {
  const key = `${projectId}:${api.conversationId ?? 'default'}:${materialKey(target)}`; const [loaded, setLoaded] = useState<{ key: string; value: MaterialView } | null>(null);
  const [history, setHistory] = useState<MaterialPage & { key: string } | null>(null);
  const [error, setError] = useState(''); const [historyError, setHistoryError] = useState(''); const [refresh, setRefresh] = useState(0);
  const [loading, setLoading] = useState(false); const [editing, setEditing] = useState(false); const [loadingHistory, setLoadingHistory] = useState(false); const failure = useLatest(onFailure);
  const command = useCommand(onFailure); const apiRef = useLatest(api);
  const localConventions = useProjectConventions(api, projectId, connected && !suppliedConventions, onFailure); const conventions = suppliedConventions ?? localConventions;
  const [conventionLocked, setConventionLocked] = useState(false); const [ledgerLocked, setLedgerLocked] = useState(false); const [commentLocked, setCommentLocked] = useState(false);
  const [commentRequest, setCommentRequest] = useState<{ key: string; value: MaterialCommentRequest } | null>(null);
  const locked = command.locked || conventionLocked || ledgerLocked || commentLocked;
  const [publishing, setPublishing] = useState<MaterialView | null>(null); const [publishedKey, setPublishedKey] = useState<string | null>(null);
  useEffect(() => { onLockedChange?.(locked); return () => onLockedChange?.(false); }, [locked, onLockedChange]);
  const mounted = useRef(true); useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  const available = materials.find(item => item.material_id === target.material_id);
  const value = loaded?.key === key ? loaded.value : available?.version === target.version && (available.kind !== 'markdown' || available.content.text !== null) ? available : null;
  const versions = history?.key === key ? history.items : [];
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => { if (value) heading.current?.focus(); }, [key, !!value]);
  useEffect(() => {
    if (!connected) return;
    let active = true; setLoading(true); setError(''); setHistoryError('');
    api.material(projectId, target.material_id, target.version).then(next => {
      if (!active) return;
      if (next.material_id !== target.material_id || next.version !== target.version) throw new ApiError('material_version_mismatch', '返回的资料与所选版本不一致，请重新读取。');
      setLoaded({ key, value: next });
    })
      .catch(failed => { if (active) { const next = asApiError(failed); setError(next.message); failure.current(next); } }).finally(() => { if (active) setLoading(false); });
    api.materialVersions(projectId, target.material_id).then(next => { if (active) setHistory({ key, ...next }); })
      .catch(failed => { if (active) { const next = asApiError(failed); setHistoryError(next.message); failure.current(next); } });
    return () => { active = false; };
  }, [api, projectId, target.material_id, target.version, key, connected, refresh, failure]);
  const latestVersion = available && value && BigInt(available.latest_version) > BigInt(value.latest_version) ? available.latest_version : value?.latest_version;
  async function moreHistory() {
    if (!connected || loadingHistory || history?.key !== key || !history.next_after) return;
    setLoadingHistory(true);
    try { const page = await api.materialVersions(projectId, target.material_id, history.next_after); if (mounted.current) { setHistory(current => current?.key === key ? { ...page, key, items: [...current.items, ...page.items] } : current); setHistoryError(''); } }
    catch (failed) { if (mounted.current) { const next = asApiError(failed); setHistoryError(next.message); failure.current(next); } }
    finally { if (mounted.current) setLoadingHistory(false); }
  }
  async function edit() {
    if (!value || !connected || editing || locked) return;
    if (value.version === latestVersion) { onEdit(value); return; }
    setEditing(true);
    try { const latest = await api.material(projectId, value.material_id); if (mounted.current) onEdit(latest); }
    catch (failed) { if (mounted.current) { const next = asApiError(failed); setError(next.message); failure.current(next); } }
    finally { if (mounted.current) setEditing(false); }
  }
  function publish() {
    if (!publishing || !api.conversationId || !connected || locked || !publishReady) return;
    const source = publishing; const conversationId = api.conversationId; const body = { command_id: newId('material-publish'), version: source.version };
    command.execute(() => apiRef.current.forConversation(projectId, conversationId).publishMaterial(projectId, source.material_id, body), () => { setPublishedKey(materialKey(source)); setPublishing(null); });
  }
  function cancelPublish() { if (!locked) { setPublishing(null); command.clear(); } }
  function open(ref: MaterialRef) { if (!locked) onOpenMaterial(ref); }
  const canPin = !!value && loaded?.key === key && connected && !loading && !error && !editing && !publishing && !locked;
  function pin() { if (canPin && value) onPin?.(materialRef(value)); }
  function comment(excerpt: MaterialCommentExcerpt | null) { if (!locked && !editing && !publishing) setCommentRequest({ key, value: { id: newId('comment-edit'), excerpt } }); }
  const managedLedger = !!value && isManagedExperimentLedger(value);
  const publishReady = !value || !isProjectConvention(value.category) || conventions.data?.items.find(item => item.material_id === value.material_id)?.adoption?.material.version === value.version;
  const toolbar = <header className="material-pane-header"><IconButton label="返回资料列表" icon={<ArrowLeft size={16}/>} disabled={locked} onClick={onBack}/>{value && <div className="material-detail-actions" role="group" aria-label="资料操作">{onPin && <IconButton label="固定在聊天旁" icon={<Pin size={16}/>} disabled={!canPin} onClick={pin}/>}<IconButton label={managedLedger ? '台账通过追加／更正提案更新' : value.version === latestVersion ? '编辑资料' : '编辑最新版本'} icon={<PencilLine size={16}/>} disabled={!connected || editing || locked || managedLedger} busy={editing} onClick={() => void edit()}/>{api.conversationId && <IconButton label={publishedKey === materialKey(value) ? '此版本已发布' : publishReady ? '发布此版本' : '先采用此版本，再发布'} icon={<Share2 size={16}/>} disabled={!connected || editing || locked || !publishReady || publishedKey === materialKey(value)} onClick={() => { command.clear(); setPublishing(value); }}/>}</div>}</header>;
  return <><section className="material-detail">
    {!value && toolbar}
    {error && <div className="material-detail-status"><ErrorNotice tone="error" role="alert" summary="资料读取失败，请重试。" detail={error}><Button size="sm" icon={<RefreshCw size={14}/>} disabled={!connected || loading} onClick={() => setRefresh(count => count + 1)}>重新读取</Button></ErrorNotice></div>}
    {!value ? <div className="material-detail-status">{loading ? <InlineLoading>正在读取资料…</InlineLoading> : !connected ? <Notice tone="warning">连接恢复后才能读取这份资料。</Notice> : null}</div> : <MaterialReader toolbar={toolbar} context={<>
      {value.inputs.length > 0 && <MaterialReferences api={api} projectId={projectId} values={value.inputs} materials={materials} connected={connected} disabled={locked} onOpen={open} onFailure={onFailure}/>}
      {value.change_note && <details key={`${key}:note`} className="material-change-note"><summary>版本说明</summary><p>{value.change_note}</p></details>}
      <details className="material-history" open><summary><History size={16}/>版本历史{history?.key === key ? ` · ${history.total}` : ''}</summary>{historyError && <ErrorNotice tone="warning" summary="版本历史读取失败，请重试。" detail={historyError}><Button size="sm" onClick={() => setRefresh(count => count + 1)} disabled={!connected || loading}>重试读取</Button></ErrorNotice>}<ol>{versions.map(version => <li key={version.version}><button type="button" aria-current={version.version === value.version ? 'true' : undefined} disabled={locked} onClick={() => open(materialRef(version))}><strong>v{version.version}{version.version === value.version ? ' · 正在查看' : ''}</strong><span>{version.change_note || '未填写变更说明'}</span><small>{materialAuthor(version, instances)} · {formatMaterialTime(version.created_at_ms)}</small></button></li>)}</ol>{history?.key === key && history.next_after && <Button size="sm" className="full-width" disabled={!connected || loadingHistory} busy={loadingHistory} onClick={() => void moreHistory()}>加载更早版本</Button>}</details>
      <section className="material-provenance"><h4>来源与使用关系</h4>{value.shared_source && <SharedMaterialSource source={value.shared_source}/>} {value.origin ? <div className="material-origin"><TaskIdentity api={api} projectId={projectId} taskId={value.origin.task_id} runId={value.origin.run_id} revision={value.origin.revision} instances={instances} worker={workers.find(worker => worker.task_id === value.origin!.task_id)} connected={connected}/>{value.origin.run_id && onOpenRun && <Button size="sm" variant="quiet" icon={<ArrowUpRight size={14}/>} disabled={locked} onClick={() => onOpenRun(value.origin!.task_id, value.origin!.run_id!)}>查看来源运行</Button>}</div> : <p>{value.shared_source ? '本对话副本，尚未关联本对话任务。' : api.conversationId ? '本对话资料，未关联具体任务。' : '项目资料，未关联具体任务。'}</p>}
        {value.content.source_path && <p className="material-source-path">登记来源：<code>{value.content.source_path}</code></p>}
      </section>
      <TechnicalDetails label="资料标识" values={{ '资料 ID': value.material_id, '资料版本': value.version }}/>
    </>}>
        <div className="material-title"><span className="material-title-icon"><MaterialGlyph value={value} size={24}/></span><div><span className="material-kind-label">{materialCategoryLabel(value.category)} · {KIND_LABEL[value.kind]}</span><h3 ref={heading} tabIndex={-1}>{value.title}</h3></div></div>
        <div className="material-metadata"><Tag>v{value.version}</Tag><span>{materialAuthor(value, instances)}</span><time>{formatMaterialTime(value.created_at_ms)}</time>{value.version === latestVersion ? <span>最新版本</span> : <Button size="sm" variant="quiet" disabled={locked} onClick={() => open({ material_id: value.material_id, version: latestVersion! })}>查看最新版本 v{latestVersion}</Button>}</div>
        <ProjectConventionControls api={api} projectId={projectId} material={value} conventions={conventions} connected={connected} disabled={command.locked || ledgerLocked || commentLocked || editing || !!publishing} instances={instances} onOpenMaterial={open} onFailure={onFailure} onLockedChange={setConventionLocked}/>
        {publishedKey === materialKey(value) && <p className="material-published-status" role="status">v{value.version} 已发布到项目共享资料。</p>}
        {!!value.tags.length && <div className="material-tags">{value.tags.map(tag => <Tag key={tag}>{tag}</Tag>)}</div>}
        {managedLedger ? <><ExperimentLedgerPanel key={key} api={api} projectId={projectId} material={value} materials={materials} instances={instances} workers={workers} connected={connected} disabled={command.locked || conventionLocked || commentLocked || editing || !!publishing} onOpenMaterial={open} onSaved={onLedgerSaved} onOpenRun={onOpenRun} onFailure={onFailure} onLockedChange={setLedgerLocked} hasMore={hasMore} loadingMore={loadingMore} onLoadMore={onLoadMore}/><details className="experiment-ledger-raw"><summary>查看保存正文与下载版本</summary><MaterialPreview key={`${key}:raw`} api={api} projectId={projectId} material={value} instances={instances} connected={connected} onFailure={onFailure} showVersion={false} onComment={comment} commentDisabled={locked || editing || !!publishing}/></details></> : <MaterialPreview key={key} api={api} projectId={projectId} material={value} instances={instances} connected={connected} onFailure={onFailure} showVersion={false} onComment={comment} commentDisabled={locked || editing || !!publishing}/>}
        <MaterialCommentsPanel key={`${key}:comments`} api={api} projectId={projectId} material={value} instances={instances} workers={workers} connected={connected} disabled={command.locked || conventionLocked || ledgerLocked || editing || !!publishing} request={commentRequest?.key === key ? commentRequest.value : null} showVersionAction={managedLedger} focusThreadId={focusThreadId} focusThreadRequest={focusThreadRequest} onOpenRun={onOpenRun} onFailure={onFailure} onLockedChange={setCommentLocked}/>
    </MaterialReader>}
  </section>{publishing && <Modal title={`发布 v${publishing.version} 到项目？`} className="material-share-modal" onClose={cancelPublish} closeDisabled={locked}>
    <div className="modal-body material-share-confirmation"><h3>{publishing.title}</h3><p>其他对话可预览、下载或导入已保存的 <strong>v{publishing.version}</strong>。之后编辑本对话资料，不会更新这次发布。</p>{!publishReady && <Notice compact tone="warning">本对话尚未采用 v{publishing.version}；先采用这个项目约定版本，再发布。</Notice>}<CommandNotice command={command} connected={connected}/></div>
    <ModalFooter><Button onClick={cancelPublish} disabled={locked}>暂不发布</Button><Button variant="primary" busy={command.busy} disabled={!connected || locked || !publishReady} onClick={publish}>确认发布 v{publishing.version}</Button></ModalFooter>
  </Modal>}</>;
}

import { useEffect, useRef, useState } from 'react';
import { ApiClient, asApiError, newId } from '../api';
import { useLabWork } from '../labActivity';
import { Button, Field, Modal, ModalFooter, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { composingKey } from '../chat/ComposerSelectors';
import { selectLibraryResource } from './resourceData';
import { readResourceSnapshot } from './resourceReads';
import { useResourceMutation } from './useResourceMutation';
import SkillEvidence from './SkillEvidence';
import type { LocalResource, LocalResourcePreview, ResourceReceipt, ResourceSelection, ResourceSelectionResult } from './types';

// Sentences written in this dialog (or returned by chat/ProjectChat.tsx) are shown as they are; any other text in
// `error` is a raw failure and goes to 详情.
const PREVIEW_MISMATCH = '导入摘要与当前资源不一致，请重新读取。';
const OTHER_CONVERSATION = '资源已导入。请返回原对话继续加入草稿，或关闭后从已保存资源中选择。';
const CONTEXT_CHANGED = '资源已导入，当前连接或对话已变化。返回原对话后可重新核对。';
const VERSION_UNREADABLE = '资源已导入，但保存的版本暂不可读取。请重新核对；若已在别处更新，可返回列表选择新版本。';
const DISCONNECTED = '资源已导入，连接恢复后可继续加入草稿。';
const HELD = '技能已保存，正在等待核对启用。请在资源库的已保存详情查看命中和正文。';
const DRAFT_FAILED = '资源已导入，暂未加入草稿，请重试。';
const LOCAL_ERRORS = new Set([PREVIEW_MISMATCH, OTHER_CONVERSATION, CONTEXT_CHANGED, VERSION_UNREADABLE, DISCONNECTED, HELD, DRAFT_FAILED,
  // chat/ProjectChat.tsx `insertResource` returns these sentences.
  '当前对话暂不可编辑，资源仍保留，可稍后继续选择。', '每条消息最多附 16 个资源提议。请返回草稿移除一项后再添加。']);

type ImportOrigin = { api: ApiClient; projectId?: string; conversationId?: string; localId: string; kind: LocalResource['kind']; onSaved: (receipt: ResourceReceipt) => void };
type SavedImport = { receipt: ResourceReceipt; origin: ImportOrigin };
type PreviewRead = { api: ApiClient; source: string; name: string; value: LocalResourcePreview };

export default function LocalResourceImportDialog({ api, resource, projectId, connected, onClose, onSaved, onUse }: {
  api: ApiClient; resource: LocalResource; projectId?: string; connected: boolean; onClose: () => void;
  onSaved: (receipt: ResourceReceipt) => void; onUse?: (selection: ResourceSelection) => ResourceSelectionResult;
}) {
  const [nameDraft, setNameDraft] = useState({ id: resource.local_id, value: resource.name });
  const name = nameDraft.id === resource.local_id ? nameDraft.value : resource.name;
  const [resourceId] = useState(() => newId(resource.kind));
  const source = JSON.stringify([projectId ?? null, api.conversationId ?? null, resource]);
  const [previewRead, setPreviewRead] = useState<PreviewRead | null>(null);
  const preview = previewRead?.api === api && previewRead.source === source && previewRead.name === name.trim() ? previewRead.value : null;
  const [reading, setReading] = useState(connected && !!name.trim()); const [error, setError] = useState('');
  const [saved, setSaved] = useState<SavedImport | null>(null); const committed = useRef<SavedImport | null>(null);
  const [adding, setAdding] = useState(false); const [draftAdded, setDraftAdded] = useState(false);
  const [held, setHeld] = useState(false);
  const mounted = useRef(true); const readSequence = useRef(0); const addingFlight = useRef(false); const notified = useRef(false); const composing = useRef(false);
  const latest = useRef({ api, resource, projectId, connected, onUse, source, name: name.trim() }); latest.current = { api, resource, projectId, connected, onUse, source, name: name.trim() };
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; readSequence.current++; }; }, []);
  useLabWork('正在核对已导入资源并加入草稿', 'pending', adding);
  const mutation = useResourceMutation(api);

  function sameDestination(origin: ImportOrigin) {
    const current = latest.current;
    return current.resource.local_id === origin.localId && current.resource.kind === origin.kind && current.projectId === origin.projectId && current.api.conversationId === origin.conversationId
      && (origin.projectId !== undefined || current.api === origin.api);
  }
  async function read() {
    const input = latest.current;
    if (!input.name || !input.connected || mutation.locked || committed.current) return;
    const request = ++readSequence.current;
    const current = () => mounted.current && request === readSequence.current && latest.current.api === input.api && latest.current.source === input.source && latest.current.name === input.name && latest.current.connected;
    setReading(true); setError(''); setPreviewRead(null); mutation.clear();
    try {
      const value = await readResourceSnapshot(() => input.api.previewLocalResource({ local_id: input.resource.local_id, resource_id: resourceId, name: input.name }), () => !current());
      if (!current()) return;
      if (value.local_id !== input.resource.local_id || value.resource_id !== resourceId || value.definition.kind !== input.resource.kind || value.definition.name !== input.name) {
        setError(PREVIEW_MISMATCH); return;
      }
      setPreviewRead({ api: input.api, source: input.source, name: input.name, value });
    } catch (error) { if (current()) setError(asApiError(error).message); }
    finally { if (mounted.current && request === readSequence.current) setReading(false); }
  }
  // Read on entry/context changes. Renaming invalidates immediately and uses the explicit update action.
  useEffect(() => {
    readSequence.current++; setPreviewRead(null); setReading(false); setError('');
    if (!committed.current && !mutation.locked && connected) void read();
    return () => { readSequence.current++; };
  }, [api, source, connected]);

  async function addToDraft(value: SavedImport) {
    const expected = value.receipt.resource; const input = latest.current;
    if (!expected || !input.onUse || addingFlight.current || draftAdded || !input.connected) return;
    if (!sameDestination(value.origin)) { setError(OTHER_CONVERSATION); return; }
    addingFlight.current = true; setAdding(true); setError('');
    const current = () => mounted.current && latest.current.api === input.api && sameDestination(value.origin);
    try {
      const result = await readResourceSnapshot(() => input.api.resources(), () => !current());
      if (!current()) { if (mounted.current) setError(CONTEXT_CHANGED); return; }
      const item = result.items.find(item => item.resource_id === expected.resource_id && item.version === expected.version && item.definition.kind === expected.kind && item.definition.name === expected.name);
      if (!item) { setError(VERSION_UNREADABLE); return; }
      if (!latest.current.connected) { setError(DISCONNECTED); return; }
      notifySaved(value);
      if (item.skill_import?.held) { setHeld(true); setError(HELD); return; }
      const use = latest.current.onUse;
      if (!use || !current()) return;
      const accepted = use(selectLibraryResource(item));
      if (accepted?.error) setError(accepted.error); else if (mounted.current) setDraftAdded(true);
    } catch { if (current()) setError(DRAFT_FAILED); }
    finally { addingFlight.current = false; if (mounted.current) setAdding(false); }
  }
  function imported(receipt: ResourceReceipt, origin: ImportOrigin) {
    if (!mounted.current) return;
    const value = { receipt, origin }; committed.current = value; setSaved(value);
    // Re-read the exact saved version before the catalog refresh starts another private-library read.
    if (latest.current.onUse && sameDestination(origin)) void addToDraft(value); else notifySaved(value);
  }
  function notifySaved(value: SavedImport) { if (!notified.current) { notified.current = true; value.origin.onSaved(value.receipt); } }
  function close() { if (committed.current) notifySaved(committed.current); onClose(); }
  const stale = mutation.error?.code === 'preview_stale' || mutation.error?.code === 'preview_expired';
  function confirm() {
    if (!preview || stale || !connected || reading || mutation.locked || committed.current) return;
    const origin = { api, projectId, conversationId: api.conversationId, localId: resource.local_id, kind: resource.kind, onSaved };
    mutation.importLocal({ command_id: newId('resource-command'), preview_id: preview.preview_id, resource_id: resourceId, confirmed: true }, receipt => imported(receipt, origin));
  }
  function rename(value: string) {
    readSequence.current++; setNameDraft({ id: resource.local_id, value }); setPreviewRead(null); setReading(false); setError(''); mutation.clear();
  }
  const importedResource = saved?.receipt.resource;
  return <Modal title={'导入' + (resource.kind === 'skill' ? ' Skill' : ' MCP') + '「' + resource.name + '」'} wide className="resource-editor" onClose={close} closeDisabled={adding || mutation.locked}>
    <div className="modal-body resource-editor-body" onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }} onKeyDown={event => { composingKey(event, composing.current); }}>
      <p className="resource-storage-note">复制到 PrismLab 资源库。</p>
      {importedResource && <Notice tone="success" compact role="status">已导入「{importedResource.name}」· v{importedResource.version}{adding ? '，正在加入草稿…' : draftAdded ? '，已加入草稿' : ''}</Notice>}
      {saved && onUse && !sameDestination(saved.origin) && <Notice tone="info" compact>资源已保存。请返回原对话继续加入草稿，或关闭后从已保存资源中选择。</Notice>}
      <Field label="保存名称"><input data-autofocus value={name} maxLength={200} disabled={mutation.locked || !!saved} onChange={event => rename(event.target.value)}/></Field>
      <dl className="resource-local-sources">{resource.sources.map(source => <div key={source.agent_id + '/' + source.path}><dt>{source.label}</dt><dd>{source.path}</dd></div>)}</dl>
      {resource.state === 'disabled' && <Notice tone="info" compact>此 MCP 在原配置中已停用。</Notice>}
      {reading && <p className="resource-import-reading" role="status">正在读取…</p>}
      {preview && <section className="resource-import-summary" aria-label="本机资源导入摘要"><h3>{saved ? '已保存内容' : '待保存内容'}</h3>{preview.definition.kind === 'skill' ? <><p>{preview.definition.files.length} 个文本文件。</p><SkillEvidence files={preview.skill_files ?? preview.definition.files} findings={preview.skill_import?.findings ?? []} sourceKey={preview.preview_id}/>{preview.skill_import?.held && <Notice tone="warning" compact>含高风险命中，保存后需核对并启用才会向 Agent 提供。</Notice>}</> : <><p>{preview.definition.transport === 'stdio' ? '本地程序' : 'HTTP'} · {preview.definition.command ?? preview.definition.url}</p><p>同时保存 {preview.definition.args.length} 项参数、{Object.keys(preview.definition.env).length} 个环境变量、{Object.keys(preview.definition.headers).length} 个请求头；私有值不在页面显示。</p></>}</section>}
      {(error || mutation.error) && <ErrorNotice tone="error" role="alert" summary={error ? LOCAL_ERRORS.has(error) ? error : '导入摘要没有读取成功，请重试。' : stale ? '摘要已过期，请重新读取。' : mutation.uncertain ? '导入结果未确认，请核对原请求。' : '导入失败，请重试。'} detail={error || mutation.error}/>}
      {mutation.note && <p role="status">{mutation.note}</p>}
      {mutation.uncertain && <div className="resource-recovery-actions"><Button onClick={mutation.reconcile} disabled={!connected || mutation.busy}>核对原请求</Button><Button onClick={mutation.retry} disabled={!connected || mutation.busy}>重试同一请求</Button></div>}
    </div>
    <ModalFooter>
      <Button onClick={close} disabled={adding || mutation.locked}>{(saved && !onUse) || draftAdded ? '完成' : '返回'}</Button>
      {saved ? onUse && !draftAdded && !held && <Button variant="primary" busy={adding} disabled={!connected || adding || !sameDestination(saved.origin)} onClick={() => void addToDraft(saved)}>重新核对并加入草稿</Button>
        : !preview || stale ? <Button variant="primary" onClick={() => void read()} busy={reading} disabled={!connected || !name.trim() || reading || mutation.locked}>{reading ? '正在读取摘要' : stale || error ? '重新读取摘要' : '更新摘要'}</Button>
        : <Button variant="primary" busy={mutation.busy} disabled={!connected || reading || mutation.locked} onClick={confirm}>{onUse ? '确认导入并加入草稿' : '确认导入资源库'}</Button>}
    </ModalFooter>
  </Modal>;
}

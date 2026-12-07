import { useEffect, useRef, useState } from 'react';
import { ApiClient, asApiError, newId } from '../api';
import { Button, Field, Modal, ModalFooter, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import SkillEvidence from './SkillEvidence';
import { useResourceMutation } from './useResourceMutation';
import type { RemoteSkillPreview, ResourceReceipt } from './types';

const PREVIEW_MISMATCH = '仓库预览与当前保存对象不一致，请重新读取。';

export default function RemoteSkillImportDialog({ api, connected, onClose, onLocal, onSaved }: { api: ApiClient; connected: boolean; onClose: () => void; onLocal: () => void; onSaved: (receipt: ResourceReceipt) => void }) {
  const [repository, setRepository] = useState(''); const [revision, setRevision] = useState(''); const [directory, setDirectory] = useState('');
  const [name, setName] = useState(''); const [description, setDescription] = useState(''); const [preview, setPreview] = useState<RemoteSkillPreview | null>(null);
  const [reading, setReading] = useState(false); const [error, setError] = useState(''); const [resourceId] = useState(() => newId('skill'));
  const mutation = useResourceMutation(api); const sequence = useRef(0); const mounted = useRef(true);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; sequence.current++; }; }, []);
  const stale = mutation.error?.code === 'preview_expired' || mutation.error?.code === 'preview_stale';
  function change(set: (value: string) => void, value: string) { sequence.current++; set(value); setPreview(null); setReading(false); setError(''); mutation.clear(); }
  async function read() {
    if (!connected || mutation.locked || reading || !repository.trim() || !name.trim()) return;
    const ticket = ++sequence.current; setReading(true); setPreview(null); setError(''); mutation.clear();
    try {
      const value = await api.resourceExtensions().previewRemoteSkill({ repository: repository.trim(), revision: revision.trim(), directory: directory.trim(), resource_id: resourceId, name: name.trim(), description: description.trim() });
      if (!mounted.current || ticket !== sequence.current) return;
      if (value.resource_id !== resourceId || value.name !== name.trim()) { setError(PREVIEW_MISMATCH); return; }
      setPreview(value);
    } catch (value) { if (mounted.current && ticket === sequence.current) setError(asApiError(value).message); }
    finally { if (mounted.current && ticket === sequence.current) setReading(false); }
  }
  function save() {
    if (!connected || mutation.locked || reading || !preview?.importable || stale) return;
    mutation.importRemote({ command_id: newId('resource-command'), resource_id: resourceId, preview_id: preview.preview_id, confirmed: true }, onSaved);
  }
  return <Modal title="导入公开仓库 Skill" onClose={onClose} closeDisabled={mutation.locked} wide className="resource-editor skill-import-dialog">
    <div className="modal-body resource-editor-body">
      <p className="resource-storage-note">匿名读取 GitHub 公开仓库。</p>
      <fieldset className="resource-form-fields" disabled={mutation.locked || reading}>
        <Field label="GitHub 仓库根地址"><input data-autofocus type="url" value={repository} onChange={event => change(setRepository, event.target.value)} placeholder="https://github.com/所有者/仓库" autoComplete="off"/></Field>
        <div className="field-columns"><Field label="分支、标签或提交" hint="留空用默认分支。"><input value={revision} onChange={event => change(setRevision, event.target.value)} maxLength={240}/></Field><Field label="技能目录" hint="留空用仓库根目录。"><input value={directory} onChange={event => change(setDirectory, event.target.value)} placeholder="skills/技能名称" maxLength={512}/></Field></div>
        <Field label="保存名称"><input value={name} onChange={event => change(setName, event.target.value)} maxLength={240}/></Field>
        <Field label="用途说明"><textarea rows={2} value={description} onChange={event => change(setDescription, event.target.value)} maxLength={2048}/></Field>
      </fieldset>
      {reading && <p role="status">正在读取…</p>}
      {preview && <>
        <dl className="resource-info-facts"><div><dt>准确提交</dt><dd>{preview.origin.commit}</dd></div><div><dt>技能目录</dt><dd>{preview.origin.directory || '仓库根目录'}</dd></div><div><dt>完整性</dt><dd>{preview.complete ? '完整目录清单' : '目录清单已截断'}</dd></div></dl>
        {preview.notices.map((notice, index) => <Notice tone="warning" compact key={index}>{notice}</Notice>)}
        {preview.held_on_import && <Notice tone="warning" compact>含高风险命中，保存后需核对并启用才会向 Agent 提供。</Notice>}
        <SkillEvidence files={preview.files} findings={preview.findings} sourceKey={preview.preview_id}/>
      </>}
      {(error || mutation.error) && <ErrorNotice tone="error" role="alert" summary={error ? error === PREVIEW_MISMATCH ? error : '预览没有读取成功，请重试。' : stale ? '预览已过期，请重新读取。' : mutation.uncertain ? '导入结果未确认，请核对原请求。' : '导入失败，请重试。'} detail={error || mutation.error}/>}
      {mutation.note && <p role="status">{mutation.note}</p>}
      {mutation.uncertain && <div className="resource-recovery-actions"><Button onClick={mutation.reconcile} disabled={!connected || mutation.busy}>核对原请求</Button><Button onClick={mutation.retry} disabled={!connected || mutation.busy}>重试同一请求</Button></div>}
    </div>
    <ModalFooter><Button onClick={onLocal} disabled={mutation.locked || reading}>改用本机文本包</Button><Button onClick={onClose} disabled={mutation.locked}>返回</Button>
      {preview?.importable && !stale ? <Button variant="primary" onClick={save} busy={mutation.busy} disabled={!connected || mutation.locked || reading}>{preview.held_on_import ? '保存 · 等待核对启用' : '确认导入'}</Button>
        : <Button variant="primary" onClick={() => void read()} busy={reading} disabled={!connected || mutation.locked || reading || !repository.trim() || !name.trim()}>{preview || stale || error ? '重新读取预览' : '读取完整预览'}</Button>}
    </ModalFooter>
  </Modal>;
}
